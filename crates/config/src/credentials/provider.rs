//! The `CredentialProvider` contract and `ListOptions`.
//!
//! The trait is dyn-compatible: methods return boxed futures
//! ([`CredentialFuture`]) that are **not** `Send`, so the public surface is the
//! same on `wasm32`. The provider object itself is `Send + Sync`, so an
//! `Arc<dyn CredentialProvider>` can be shared across threads. The crate has no
//! executor; futures depend on `core::future::Future` and `core::pin::Pin` only.

use core::future::{Future, ready};
use core::pin::Pin;

use crate::credentials::error::CredentialStoreError;
use crate::credentials::key::MAX_KEY_BYTES;
use crate::credentials::secret::SecretString;

/// The boxed, non-`Send` future returned by every provider method.
///
/// # Examples
///
/// ```
/// use std::future::ready;
///
/// use pawells_config::credentials::CredentialFuture;
///
/// let future: CredentialFuture<'static, u8> = Box::pin(ready(Ok(1)));
/// # drop(future);
/// ```
pub type CredentialFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, CredentialStoreError>> + 'a>>;

/// Options for [`CredentialProvider::list`].
///
/// `list` returns the keys that start with `prefix` (`None` and `Some("")`
/// match every key) and, when `start_after` is set, are strictly greater
/// than it, sorted ascending by UTF-8 byte order, after dropping `skip` keys
/// and keeping at most `limit` (`None` keeps all remaining).
///
/// `start_after` is the continuation cursor: to page through a listing, pass
/// the last key of the previous page and leave `skip` at 0. A provider can
/// answer that from an ordered index in O(log n + page), where a growing
/// `skip` costs a walk over every earlier key on each page.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::ListOptions;
///
/// let options = ListOptions::new().with_prefix("app.").with_skip(10).with_limit(5);
/// assert_eq!(options.prefix.as_deref(), Some("app."));
/// assert_eq!(options.skip, 10);
/// assert_eq!(options.limit, Some(5));
///
/// // The next page after the key "app.k042".
/// let next = ListOptions::new().with_prefix("app.").with_start_after("app.k042").with_limit(5);
/// assert_eq!(next.start_after.as_deref(), Some("app.k042"));
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
    /// Only keys starting with this text are listed; `None` lists every key.
    pub prefix: Option<String>,
    /// Number of matching keys to drop from the front of the sorted result.
    pub skip: usize,
    /// Maximum number of keys to return; `None` returns every remaining key.
    pub limit: Option<usize>,
    /// Continuation cursor: only keys strictly greater than this text (in
    /// UTF-8 byte order) are listed. Applied with `prefix`, before `skip` and
    /// `limit`. The cursor need not be a stored key, and a cursor at or past
    /// the last key gives an empty page. `None` starts at the first key.
    pub start_after: Option<String>,
}

impl ListOptions {
    /// Options that list every key from the start.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// let options = ListOptions::new();
    /// assert_eq!(options.prefix, None);
    /// assert_eq!(options.skip, 0);
    /// assert_eq!(options.limit, None);
    /// assert_eq!(options.start_after, None);
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            prefix: None,
            skip: 0,
            limit: None,
            start_after: None,
        }
    }

    /// Restricts the listing to keys starting with `prefix`.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// assert_eq!(ListOptions::new().with_prefix("a").prefix.as_deref(), Some("a"));
    /// ```
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// Drops `skip` matching keys from the front of the sorted result.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// assert_eq!(ListOptions::new().with_skip(3).skip, 3);
    /// ```
    #[must_use]
    pub const fn with_skip(mut self, skip: usize) -> Self {
        self.skip = skip;
        self
    }

    /// Keeps at most `limit` keys after skipping.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// assert_eq!(ListOptions::new().with_limit(2).limit, Some(2));
    /// ```
    #[must_use]
    pub const fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Lists only keys strictly greater than `key`: the continuation cursor.
    /// Pass the last key of the previous page to get the next one.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// let options = ListOptions::new().with_start_after("b").with_limit(2);
    /// assert_eq!(options.start_after.as_deref(), Some("b"));
    /// ```
    #[must_use]
    pub fn with_start_after(mut self, key: impl Into<String>) -> Self {
        self.start_after = Some(key.into());
        self
    }

    /// Whether `key` passes the `prefix` and `start_after` filters (not
    /// `skip` or `limit`). A provider that filters a sorted key sequence
    /// itself can use it to apply the same rule.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::ListOptions;
    ///
    /// let options = ListOptions::new().with_prefix("a").with_start_after("ab");
    /// assert!(!options.matches("ab"));
    /// assert!(options.matches("ac"));
    /// assert!(!options.matches("b"));
    /// ```
    #[must_use]
    pub fn matches(&self, key: &str) -> bool {
        self.prefix
            .as_deref()
            .is_none_or(|prefix| key.starts_with(prefix))
            && self
                .start_after
                .as_deref()
                .is_none_or(|cursor| key > cursor)
    }
}

/// A store of secret values addressed by string keys.
///
/// Key validity is [`validate_key`](crate::credentials::validate_key). Results for an
/// invalid key: `get` is `NotFound`, `set` is `InvalidKey`, `delete` succeeds,
/// `exists` is `Ok(false)`; no store call is made. `list` returns the keys
/// matching the prefix and strictly after the `start_after` cursor in
/// ascending UTF-8 byte order, then applies `skip` and `limit`; it never
/// returns values.
///
/// # Examples
///
/// ```
/// use std::future::{Future, ready};
/// use std::pin::pin;
/// use std::task::{Context, Poll, Waker};
///
/// use pawells_config::credentials::CredentialStoreError;
/// use pawells_config::credentials::{CredentialFuture, CredentialProvider, ListOptions};
/// use pawells_config::credentials::SecretString;
///
/// struct Empty;
///
/// impl CredentialProvider for Empty {
///     fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
///         Box::pin(ready(Err(CredentialStoreError::NotFound { key: key.to_owned() })))
///     }
///     fn set<'a>(&'a self, _key: &'a str, _value: &'a SecretString) -> CredentialFuture<'a, ()> {
///         Box::pin(ready(Ok(())))
///     }
///     fn delete<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, ()> {
///         Box::pin(ready(Ok(())))
///     }
///     fn list<'a>(&'a self, _options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
///         Box::pin(ready(Ok(Vec::new())))
///     }
/// }
///
/// let provider = Empty;
/// let mut future = pin!(provider.exists("api"));
/// let mut cx = Context::from_waker(Waker::noop());
/// assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(Ok(false))));
/// ```
pub trait CredentialProvider: Send + Sync {
    /// Returns the stored value verbatim.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::NotFound`] for a missing or invalid key;
    /// otherwise the provider's coded errors.
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString>;

    /// Stores or overwrites the value; the stored value equals `value` exactly
    /// (including the empty string).
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::InvalidKey`] for an invalid key (no store call
    /// is made); otherwise the provider's coded errors.
    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()>;

    /// Deletes the value. Idempotent: a missing or invalid key succeeds.
    ///
    /// # Errors
    ///
    /// The provider's coded errors.
    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()>;

    /// Lists keys per [`ListOptions`]; values are never part of the result.
    ///
    /// Every option is part of the contract, the `start_after` cursor
    /// included: a provider that ignores it returns pages that do not
    /// advance. The callers in this crate detect that (a page whose first key
    /// is not after the cursor) and fall back to `skip`, but other callers
    /// need not.
    ///
    /// # Errors
    ///
    /// The provider's coded errors.
    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>>;

    /// Whether `get` would succeed. A missing or invalid key is `Ok(false)`.
    ///
    /// The default body calls [`get`](Self::get) and maps `NotFound` to
    /// `false`; providers that can answer without reading the value override it.
    ///
    /// # Errors
    ///
    /// Any error of `get` other than `NotFound`.
    fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
        Box::pin(async move {
            match self.get(key).await {
                Ok(_) => Ok(true),
                Err(CredentialStoreError::NotFound { .. }) => Ok(false),
                Err(error) => Err(error),
            }
        })
    }

    /// The longest key, in UTF-8 bytes, this provider accepts.
    ///
    /// The default is [`MAX_KEY_BYTES`], the limit of
    /// [`validate_key`](crate::credentials::validate_key). A provider that changes
    /// keys before it stores them overrides it with the limit a caller's key
    /// actually has: [`NamespacedCredentialStore`](crate::credentials::NamespacedCredentialStore)
    /// returns its wrapped provider's limit less the `<namespace>.` prefix. A
    /// valid key longer than this is an invalid key for this provider, with
    /// the same per-operation results as any other invalid key. The contract
    /// suite builds its key-length cases from this value; it must be between
    /// 1 and [`MAX_KEY_BYTES`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::MAX_KEY_BYTES;
    /// use pawells_config::credentials::MemoryCredentialProvider;
    /// use pawells_config::credentials::CredentialProvider;
    ///
    /// assert_eq!(MemoryCredentialProvider::new().max_key_bytes(), MAX_KEY_BYTES);
    /// ```
    fn max_key_bytes(&self) -> usize {
        MAX_KEY_BYTES
    }

    /// Whether [`set_if_equals`](Self::set_if_equals) is implemented.
    ///
    /// The default is `false`. A provider that overrides `set_if_equals` must
    /// override this to return `true`; the contract suite runs its
    /// conditional-write cases only for such providers.
    fn supports_conditional_set(&self) -> bool {
        false
    }

    /// Replaces the stored value with `value` only when it still equals
    /// `expected` (compare-and-set on the stored bytes).
    ///
    /// A missing key does not equal any `expected`, so it is a conflict, and
    /// nothing is written. The comparison and the write are one atomic step in
    /// the provider.
    ///
    /// The default body fails with the not-supported error
    /// ([`conditional_set_not_supported`]) without touching the store, so a
    /// provider that has no conditional write need not implement it.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::InvalidKey`] for an invalid key; a conflict
    /// ([`conditional_set_conflict`], tested with
    /// [`is_conditional_set_conflict`]) when the stored value differs from
    /// `expected` or the key is missing; the not-supported error when the
    /// provider has no conditional write; otherwise the provider's coded
    /// errors. No error carries a value.
    fn set_if_equals<'a>(
        &'a self,
        _key: &'a str,
        _expected: &'a SecretString,
        _value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(ready(Err(conditional_set_not_supported())))
    }

    /// Whether [`set_if_absent`](Self::set_if_absent) and
    /// [`delete_if_equals`](Self::delete_if_equals) are implemented.
    ///
    /// The default is `false`. A provider that overrides either method must
    /// override both and return `true` here. The hashed-name pass of
    /// `reencrypt` moves an entry with these two steps when the inner
    /// provider advertises them.
    fn supports_conditional_move(&self) -> bool {
        false
    }

    /// Writes `value` only when no entry exists at `key` (create-if-absent).
    /// The existence check and the write are one atomic step in the provider.
    ///
    /// The default body fails with the not-supported error without touching
    /// the store.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::InvalidKey`] for an invalid key; a conflict
    /// ([`conditional_set_conflict`]) when an entry exists; the not-supported
    /// error when the provider has no such write; otherwise the provider's
    /// coded errors. No error carries a value.
    fn set_if_absent<'a>(
        &'a self,
        _key: &'a str,
        _value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(ready(Err(conditional_set_not_supported())))
    }

    /// Deletes the entry at `key` only when its stored value still equals
    /// `expected`. The comparison and the delete are one atomic step in the
    /// provider.
    ///
    /// The default body fails with the not-supported error without touching
    /// the store.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::InvalidKey`] for an invalid key; a conflict
    /// ([`conditional_set_conflict`]) when the stored value differs from
    /// `expected` or the key is missing; the not-supported error when the
    /// provider has no such delete; otherwise the provider's coded errors.
    /// No error carries a value.
    fn delete_if_equals<'a>(
        &'a self,
        _key: &'a str,
        _expected: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(ready(Err(conditional_set_not_supported())))
    }
}

/// The error of a provider that has no conditional write:
/// [`CredentialStoreError::ConditionalSetNotSupported`].
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::conditional_set_not_supported;
/// use pawells_config::credentials::{CredentialErrorCode, CredentialStoreError};
///
/// let error = conditional_set_not_supported();
/// assert_eq!(error, CredentialStoreError::ConditionalSetNotSupported);
/// assert_eq!(error.code(), CredentialErrorCode::ConditionalSetNotSupported);
/// ```
#[must_use]
pub const fn conditional_set_not_supported() -> CredentialStoreError {
    CredentialStoreError::ConditionalSetNotSupported
}

/// The error of a conditional write whose expected value did not match:
/// [`CredentialStoreError::ConditionalSetConflict`].
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::{conditional_set_conflict, is_conditional_set_conflict};
///
/// assert!(is_conditional_set_conflict(&conditional_set_conflict()));
/// ```
#[must_use]
pub const fn conditional_set_conflict() -> CredentialStoreError {
    CredentialStoreError::ConditionalSetConflict
}

/// Whether `error` is the conflict of a conditional write.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::{
///     conditional_set_conflict, conditional_set_not_supported, is_conditional_set_conflict,
/// };
///
/// assert!(is_conditional_set_conflict(&conditional_set_conflict()));
/// assert!(!is_conditional_set_conflict(&conditional_set_not_supported()));
/// ```
#[must_use]
pub fn is_conditional_set_conflict(error: &CredentialStoreError) -> bool {
    matches!(error, CredentialStoreError::ConditionalSetConflict)
}

/// Whether `error` says the provider has no conditional write.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::{
///     conditional_set_conflict, conditional_set_not_supported, is_conditional_set_not_supported,
/// };
///
/// assert!(is_conditional_set_not_supported(&conditional_set_not_supported()));
/// assert!(!is_conditional_set_not_supported(&conditional_set_conflict()));
/// ```
#[must_use]
pub fn is_conditional_set_not_supported(error: &CredentialStoreError) -> bool {
    matches!(error, CredentialStoreError::ConditionalSetNotSupported)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::ready;
    use std::sync::{Arc, Mutex};

    use crate::test_support::block_on;

    use super::*;
    use crate::credentials::key::validate_key;

    /// Minimal provider that relies on the default `exists`.
    #[derive(Default)]
    struct Double {
        map: Mutex<BTreeMap<String, SecretString>>,
        fail: bool,
    }

    impl CredentialProvider for Double {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            let result = if self.fail {
                Err(CredentialStoreError::StoreFailure {
                    operation: "get",
                    backend_code: None,
                })
            } else {
                self.map.lock().unwrap().get(key).cloned().ok_or_else(|| {
                    CredentialStoreError::NotFound {
                        key: key.to_owned(),
                    }
                })
            };
            Box::pin(ready(result))
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            let result = validate_key(key).map(|()| {
                self.map
                    .lock()
                    .unwrap()
                    .insert(key.to_owned(), value.clone());
            });
            Box::pin(ready(result))
        }

        fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
            self.map.lock().unwrap().remove(key);
            Box::pin(ready(Ok(())))
        }

        fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            let prefix = options.prefix.as_deref().unwrap_or("");
            let keys = self
                .map
                .lock()
                .unwrap()
                .keys()
                .filter(|key| key.starts_with(prefix))
                .skip(options.skip)
                .take(options.limit.unwrap_or(usize::MAX))
                .cloned()
                .collect();
            Box::pin(ready(Ok(keys)))
        }
    }

    #[test]
    fn dyn_compatible_and_shareable() {
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn CredentialProvider>();
        assert_send_sync::<Arc<dyn CredentialProvider>>();

        let provider: Arc<dyn CredentialProvider> = Arc::new(Double::default());
        block_on(provider.set("k", &SecretString::new("v"))).unwrap();
        assert_eq!(block_on(provider.get("k")).unwrap().expose_secret(), "v");
        let all = ListOptions::new();
        assert_eq!(block_on(provider.list(&all)).unwrap(), vec!["k".to_owned()]);
        block_on(provider.delete("k")).unwrap();
        assert!(block_on(provider.delete("k")).is_ok());
    }

    #[test]
    fn default_exists_maps_not_found_to_false() {
        let provider: Arc<dyn CredentialProvider> = Arc::new(Double::default());
        assert!(!block_on(provider.exists("k")).unwrap());
        block_on(provider.set("k", &SecretString::new(""))).unwrap();
        assert!(block_on(provider.exists("k")).unwrap());
        block_on(provider.delete("k")).unwrap();
        assert!(!block_on(provider.exists("k")).unwrap());
    }

    #[test]
    fn default_exists_propagates_other_errors() {
        let provider = Double {
            fail: true,
            ..Double::default()
        };
        assert_eq!(
            block_on(provider.exists("k")),
            Err(CredentialStoreError::StoreFailure {
                operation: "get",
                backend_code: None,
            })
        );
    }

    #[test]
    fn default_conditional_set_is_not_supported_and_writes_nothing() {
        const SENTINEL: &str = "s3cr3t-sentinel-VALUE";
        let provider = Double::default();
        assert!(!provider.supports_conditional_set());
        block_on(provider.set("k", &SecretString::new("old"))).unwrap();
        let error = block_on(provider.set_if_equals(
            "k",
            &SecretString::new("old"),
            &SecretString::new(SENTINEL),
        ))
        .unwrap_err();
        assert!(is_conditional_set_not_supported(&error));
        assert!(!is_conditional_set_conflict(&error));
        assert!(!error.to_string().contains(SENTINEL));
        assert!(!format!("{error:?}").contains(SENTINEL));
        assert_eq!(block_on(provider.get("k")).unwrap().expose_secret(), "old");
    }

    #[test]
    fn conflict_and_not_supported_are_distinct_variants() {
        let conflict = conditional_set_conflict();
        let unsupported = conditional_set_not_supported();
        assert_ne!(conflict, unsupported);
        assert!(is_conditional_set_conflict(&conflict));
        assert!(is_conditional_set_not_supported(&unsupported));
        assert!(!is_conditional_set_conflict(&unsupported));
        assert!(!is_conditional_set_not_supported(&conflict));
        assert!(!is_conditional_set_conflict(
            &CredentialStoreError::NotFound {
                key: "k".to_owned()
            }
        ));
    }

    #[test]
    fn list_options_defaults_and_builders() {
        let defaults = ListOptions::new();
        assert_eq!(defaults, ListOptions::default());
        assert_eq!(defaults.prefix, None);
        assert_eq!(defaults.skip, 0);
        assert_eq!(defaults.limit, None);

        let options = ListOptions::new()
            .with_prefix(String::from("app."))
            .with_skip(2)
            .with_limit(0);
        assert_eq!(options.prefix.as_deref(), Some("app."));
        assert_eq!(options.skip, 2);
        assert_eq!(options.limit, Some(0));
        assert_eq!(options.clone(), options);
        assert_ne!(options, defaults);
    }

    #[test]
    fn list_options_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ListOptions>();
    }
}

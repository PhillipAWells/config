//! Key-prefix isolation wrapper over a credential provider.
//!
//! [`NamespacedCredentialStore`] qualifies every bare key as `<namespace>.<key>`
//! before it reaches the wrapped provider and strips the prefix from listed
//! keys. It is itself a [`CredentialProvider`], so wrappers nest
//! (`a.b.key`).

use core::fmt;
use std::sync::Arc;

use crate::credentials::error::CredentialStoreError;
use crate::credentials::key::{NAMESPACE_SEPARATOR, validate_key, validate_namespace};
use crate::credentials::provider::{CredentialFuture, CredentialProvider, ListOptions};
use crate::credentials::secret::SecretString;

/// A namespace-scoped view over a [`CredentialProvider`].
///
/// The wrapped provider only sees qualified keys `<namespace>.<key>`. Two
/// instances with different namespaces over one provider never see each
/// other's keys, because a namespace contains no dot.
///
/// This namespace is a key prefix. It is not the registry label of
/// [`CredentialStore`](crate::credentials::CredentialStore), which selects a
/// provider, accepts any string and leaves keys unchanged.
///
/// The longest bare key is the wrapped provider's
/// [`max_key_bytes`](CredentialProvider::max_key_bytes) less the
/// `<namespace>.` prefix (at least 767 bytes over a root provider, because a
/// namespace is at most [`MAX_NAMESPACE_BYTES`](crate::credentials::MAX_NAMESPACE_BYTES)
/// bytes); this view's `max_key_bytes` returns it, so the qualified key always
/// fits the wrapped provider. A bare key over it is invalid here.
///
/// An invalid bare key gets the provider contract's result: `get` is
/// `NotFound`, `set` is `InvalidKey`, `delete` succeeds and `exists` is
/// `Ok(false)`, all without calling the wrapped provider.
///
/// # Examples
///
/// ```
/// use std::future::{Future, ready};
/// use std::pin::pin;
/// use std::sync::Arc;
/// use std::task::{Context, Poll, Waker};
///
/// use pawells_config::credentials::CredentialStoreError;
/// use pawells_config::credentials::NamespacedCredentialStore;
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
/// let store = NamespacedCredentialStore::new(Arc::new(Empty), "prod").unwrap();
/// assert_eq!(store.namespace(), "prod");
/// assert!(NamespacedCredentialStore::new(Arc::new(Empty), "a.b").is_err());
///
/// let mut future = pin!(store.exists("api"));
/// let mut cx = Context::from_waker(Waker::noop());
/// assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(Ok(false))));
/// ```
pub struct NamespacedCredentialStore {
    provider: Arc<dyn CredentialProvider>,
    namespace: String,
    /// `<namespace>.`, computed once.
    prefix: String,
}

impl NamespacedCredentialStore {
    /// Wraps `provider` in `namespace`.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::NamespaceInvalid`] when `namespace` is empty,
    /// longer than [`MAX_NAMESPACE_BYTES`](crate::credentials::MAX_NAMESPACE_BYTES)
    /// bytes or contains a dot; the namespace is not echoed.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use pawells_config::credentials::CredentialStoreError;
    /// use pawells_config::credentials::NamespacedCredentialStore;
    /// use pawells_config::credentials::{CredentialFuture, CredentialProvider, ListOptions};
    /// use pawells_config::credentials::SecretString;
    ///
    /// # struct Nop;
    /// # impl CredentialProvider for Nop {
    /// #     fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
    /// #         Box::pin(std::future::ready(Err(CredentialStoreError::NotFound { key: key.to_owned() })))
    /// #     }
    /// #     fn set<'a>(&'a self, _k: &'a str, _v: &'a SecretString) -> CredentialFuture<'a, ()> {
    /// #         Box::pin(std::future::ready(Ok(())))
    /// #     }
    /// #     fn delete<'a>(&'a self, _k: &'a str) -> CredentialFuture<'a, ()> {
    /// #         Box::pin(std::future::ready(Ok(())))
    /// #     }
    /// #     fn list<'a>(&'a self, _o: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
    /// #         Box::pin(std::future::ready(Ok(Vec::new())))
    /// #     }
    /// # }
    /// let error = NamespacedCredentialStore::new(Arc::new(Nop), "").unwrap_err();
    /// assert_eq!(error, CredentialStoreError::NamespaceInvalid { reason: "empty" });
    /// ```
    pub fn new(
        provider: Arc<dyn CredentialProvider>,
        namespace: impl Into<String>,
    ) -> Result<Self, CredentialStoreError> {
        let namespace = namespace.into();
        validate_namespace(&namespace)?;
        let mut prefix = String::with_capacity(namespace.len() + 1);
        prefix.push_str(&namespace);
        prefix.push(NAMESPACE_SEPARATOR);
        Ok(Self {
            provider,
            namespace,
            prefix,
        })
    }

    /// The namespace of this view.
    ///
    /// # Examples
    ///
    /// See [`NamespacedCredentialStore`].
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// [`validate_key`] plus the bare-key limit of this view; a key the
    /// qualification would push over the wrapped provider's limit is
    /// `InvalidKey` with reason `"too long"`.
    fn check_key(&self, key: &str) -> Result<(), CredentialStoreError> {
        validate_key(key)?;
        if key.len() > self.max_key_bytes() {
            return Err(CredentialStoreError::InvalidKey { reason: "too long" });
        }
        Ok(())
    }

    fn qualify(&self, key: &str) -> String {
        let mut qualified = String::with_capacity(self.prefix.len() + key.len());
        qualified.push_str(&self.prefix);
        qualified.push_str(key);
        qualified
    }
}

impl fmt::Debug for NamespacedCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamespacedCredentialStore")
            .field("namespace", &self.namespace)
            .finish()
    }
}

impl CredentialProvider for NamespacedCredentialStore {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        Box::pin(async move {
            if self.check_key(key).is_err() {
                return Err(CredentialStoreError::NotFound {
                    key: key.to_owned(),
                });
            }
            let qualified = self.qualify(key);
            match self.provider.get(&qualified).await {
                // The namespace qualification is an implementation detail: report the key
                // the caller asked for, not the qualified one.
                Err(CredentialStoreError::NotFound { .. }) => Err(CredentialStoreError::NotFound {
                    key: key.to_owned(),
                }),
                other => other,
            }
        })
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
        Box::pin(async move {
            self.check_key(key)?;
            let qualified = self.qualify(key);
            self.provider.set(&qualified, value).await
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
        Box::pin(async move {
            if self.check_key(key).is_err() {
                return Ok(());
            }
            let qualified = self.qualify(key);
            self.provider.delete(&qualified).await
        })
    }

    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        Box::pin(async move {
            let mut prefix = self.prefix.clone();
            prefix.push_str(options.prefix.as_deref().unwrap_or(""));
            let mut wrapped = ListOptions::new()
                .with_prefix(prefix)
                .with_skip(options.skip);
            wrapped.limit = options.limit;
            // Every key of the namespace starts with the prefix, so "after
            // the qualified cursor" is "after the bare cursor" among them.
            wrapped.start_after = options.start_after.as_deref().map(|key| self.qualify(key));
            let keys = self.provider.list(&wrapped).await?;
            // Strip the prefix in place: the returned strings are reused.
            keys.into_iter()
                .map(|mut key| {
                    if key.starts_with(self.prefix.as_str()) {
                        key.drain(..self.prefix.len());
                        Ok(key)
                    } else {
                        Err(CredentialStoreError::KeyPrefixMismatch {
                            expected_prefix: self.prefix.clone(),
                            qualified_key: key,
                        })
                    }
                })
                .collect()
        })
    }

    fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
        Box::pin(async move {
            if self.check_key(key).is_err() {
                return Ok(false);
            }
            let qualified = self.qualify(key);
            self.provider.exists(&qualified).await
        })
    }

    fn max_key_bytes(&self) -> usize {
        self.provider
            .max_key_bytes()
            .saturating_sub(self.prefix.len())
    }

    fn supports_conditional_set(&self) -> bool {
        self.provider.supports_conditional_set()
    }

    fn set_if_equals<'a>(
        &'a self,
        key: &'a str,
        expected: &'a SecretString,
        value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(async move {
            self.check_key(key)?;
            let qualified = self.qualify(key);
            self.provider
                .set_if_equals(&qualified, expected, value)
                .await
        })
    }

    fn supports_conditional_move(&self) -> bool {
        self.provider.supports_conditional_move()
    }

    fn set_if_absent<'a>(
        &'a self,
        key: &'a str,
        value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(async move {
            self.check_key(key)?;
            let qualified = self.qualify(key);
            self.provider.set_if_absent(&qualified, value).await
        })
    }

    fn delete_if_equals<'a>(
        &'a self,
        key: &'a str,
        expected: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        Box::pin(async move {
            self.check_key(key)?;
            let qualified = self.qualify(key);
            self.provider.delete_if_equals(&qualified, expected).await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::ready;
    use std::sync::Mutex;

    use crate::test_support::block_on;

    use super::*;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Call {
        Get(String),
        Set(String),
        Delete(String),
        Exists(String),
        List {
            prefix: Option<String>,
            skip: usize,
            limit: Option<usize>,
            start_after: Option<String>,
        },
    }

    /// Map-backed provider that records the calls it receives.
    #[derive(Default)]
    struct Recorder {
        map: Mutex<BTreeMap<String, SecretString>>,
        calls: Mutex<Vec<Call>>,
        forced_list: Mutex<Option<Vec<String>>>,
    }

    impl Recorder {
        fn log(&self, call: Call) {
            self.calls.lock().unwrap().push(call);
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn keys(&self) -> Vec<String> {
            self.map.lock().unwrap().keys().cloned().collect()
        }
    }

    impl CredentialProvider for Recorder {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            self.log(Call::Get(key.to_owned()));
            let result = self.map.lock().unwrap().get(key).cloned().ok_or_else(|| {
                CredentialStoreError::NotFound {
                    key: key.to_owned(),
                }
            });
            Box::pin(ready(result))
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            self.log(Call::Set(key.to_owned()));
            let result = validate_key(key).map(|()| {
                self.map
                    .lock()
                    .unwrap()
                    .insert(key.to_owned(), value.clone());
            });
            Box::pin(ready(result))
        }

        fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
            self.log(Call::Delete(key.to_owned()));
            self.map.lock().unwrap().remove(key);
            Box::pin(ready(Ok(())))
        }

        fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            self.log(Call::List {
                prefix: options.prefix.clone(),
                skip: options.skip,
                limit: options.limit,
                start_after: options.start_after.clone(),
            });
            if let Some(forced) = self.forced_list.lock().unwrap().clone() {
                return Box::pin(ready(Ok(forced)));
            }
            let keys = self
                .map
                .lock()
                .unwrap()
                .keys()
                .filter(|key| options.matches(key))
                .skip(options.skip)
                .take(options.limit.unwrap_or(usize::MAX))
                .cloned()
                .collect();
            Box::pin(ready(Ok(keys)))
        }

        fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
            self.log(Call::Exists(key.to_owned()));
            let present = self.map.lock().unwrap().contains_key(key);
            Box::pin(ready(Ok(present)))
        }
    }

    fn wrap(recorder: &Arc<Recorder>, namespace: &str) -> NamespacedCredentialStore {
        NamespacedCredentialStore::new(
            Arc::clone(recorder) as Arc<dyn CredentialProvider>,
            namespace,
        )
        .unwrap()
    }

    fn keys_of(store: &NamespacedCredentialStore, options: &ListOptions) -> Vec<String> {
        block_on(store.list(options)).unwrap()
    }

    #[test]
    fn every_operation_qualifies_the_key() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        block_on(store.set("k", &SecretString::new("v"))).unwrap();
        assert_eq!(block_on(store.get("k")).unwrap().expose_secret(), "v");
        assert!(block_on(store.exists("k")).unwrap());
        block_on(store.delete("k")).unwrap();
        assert_eq!(
            recorder.calls(),
            vec![
                Call::Set("ns.k".into()),
                Call::Get("ns.k".into()),
                Call::Exists("ns.k".into()),
                Call::Delete("ns.k".into()),
            ]
        );
        assert!(recorder.keys().is_empty());
        assert!(!block_on(store.exists("k")).unwrap());
        assert_eq!(
            block_on(store.get("k")),
            Err(CredentialStoreError::NotFound { key: "k".into() })
        );
    }

    #[test]
    fn list_passes_prefix_skip_and_limit_and_strips() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        for key in ["a", "b", "c", "app.x", "app.y"] {
            block_on(store.set(key, &SecretString::new("v"))).unwrap();
        }
        recorder.calls.lock().unwrap().clear();

        assert_eq!(
            keys_of(&store, &ListOptions::new()),
            vec!["a", "app.x", "app.y", "b", "c"]
        );
        let options = ListOptions::new()
            .with_prefix("app.")
            .with_skip(1)
            .with_limit(5);
        assert_eq!(keys_of(&store, &options), vec!["app.y"]);
        let options = ListOptions::new()
            .with_prefix("")
            .with_skip(2)
            .with_limit(2);
        assert_eq!(keys_of(&store, &options), vec!["app.y", "b"]);

        assert_eq!(
            recorder.calls(),
            vec![
                Call::List {
                    prefix: Some("ns.".into()),
                    skip: 0,
                    limit: None,
                    start_after: None,
                },
                Call::List {
                    prefix: Some("ns.app.".into()),
                    skip: 1,
                    limit: Some(5),
                    start_after: None,
                },
                Call::List {
                    prefix: Some("ns.".into()),
                    skip: 2,
                    limit: Some(2),
                    start_after: None,
                },
            ]
        );
    }

    #[test]
    fn list_qualifies_the_cursor_and_strips_the_result() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        let other = wrap(&recorder, "nt");
        for key in ["a", "app.x", "app.y", "b", "c"] {
            block_on(store.set(key, &SecretString::new("v"))).unwrap();
        }
        block_on(other.set("0", &SecretString::new("v"))).unwrap();
        recorder.calls.lock().unwrap().clear();
        let after = |cursor: &str| keys_of(&store, &ListOptions::new().with_start_after(cursor));
        // On, before, between and past the keys; never into another namespace.
        assert_eq!(after("app.x"), vec!["app.y", "b", "c"]);
        assert_eq!(after(""), vec!["a", "app.x", "app.y", "b", "c"]);
        assert_eq!(after("ab"), vec!["app.x", "app.y", "b", "c"]);
        assert_eq!(after("c"), Vec::<String>::new());
        assert_eq!(after("zz"), Vec::<String>::new());
        let options = ListOptions::new()
            .with_prefix("app.")
            .with_start_after("a")
            .with_skip(1)
            .with_limit(1);
        assert_eq!(keys_of(&store, &options), vec!["app.y"]);
        let options = ListOptions::new()
            .with_prefix("app.")
            .with_start_after("app.y");
        assert!(keys_of(&store, &options).is_empty());
        assert_eq!(
            recorder.calls().first(),
            Some(&Call::List {
                prefix: Some("ns.".into()),
                skip: 0,
                limit: None,
                start_after: Some("ns.app.x".into()),
            })
        );
        // Paging by cursor collects every key once.
        let mut collected: Vec<String> = Vec::new();
        loop {
            let mut options = ListOptions::new().with_limit(2);
            if let Some(last) = collected.last() {
                options = options.with_start_after(last.clone());
            }
            let page = keys_of(&store, &options);
            let short = page.len() < 2;
            collected.extend(page);
            if short {
                break;
            }
        }
        assert_eq!(collected, vec!["a", "app.x", "app.y", "b", "c"]);
    }

    #[test]
    fn list_with_a_foreign_key_is_a_prefix_mismatch() {
        let recorder = Arc::new(Recorder::default());
        *recorder.forced_list.lock().unwrap() =
            Some(vec!["ns.good".to_owned(), "other.bad".to_owned()]);
        let store = wrap(&recorder, "ns");
        assert_eq!(
            block_on(store.list(&ListOptions::new())),
            Err(CredentialStoreError::KeyPrefixMismatch {
                expected_prefix: "ns.".into(),
                qualified_key: "other.bad".into(),
            })
        );
    }

    #[test]
    fn empty_bare_key_never_reaches_the_wrapped_provider() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        assert_eq!(
            block_on(store.set("", &SecretString::new("v"))),
            Err(CredentialStoreError::InvalidKey { reason: "empty" })
        );
        assert_eq!(
            block_on(store.get("")),
            Err(CredentialStoreError::NotFound { key: String::new() })
        );
        assert!(block_on(store.delete("")).is_ok());
        assert!(!block_on(store.exists("")).unwrap());
        assert!(block_on(store.set("a\0b", &SecretString::new("v"))).is_err());
        assert!(recorder.calls().is_empty());
        assert!(recorder.keys().is_empty());
    }

    #[test]
    fn dotted_bare_keys_round_trip() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        block_on(store.set("a.b.c", &SecretString::new("v"))).unwrap();
        assert_eq!(recorder.keys(), vec!["ns.a.b.c".to_owned()]);
        assert_eq!(block_on(store.get("a.b.c")).unwrap().expose_secret(), "v");
        assert_eq!(keys_of(&store, &ListOptions::new()), vec!["a.b.c"]);
    }

    #[test]
    fn namespaces_over_one_provider_are_isolated() {
        let recorder = Arc::new(Recorder::default());
        let first = wrap(&recorder, "ns");
        let second = wrap(&recorder, "ns2");
        block_on(first.set("k", &SecretString::new("one"))).unwrap();
        block_on(second.set("k", &SecretString::new("two"))).unwrap();
        block_on(second.set("only", &SecretString::new("x"))).unwrap();

        assert_eq!(block_on(first.get("k")).unwrap().expose_secret(), "one");
        assert_eq!(block_on(second.get("k")).unwrap().expose_secret(), "two");
        assert!(!block_on(first.exists("only")).unwrap());
        assert_eq!(keys_of(&first, &ListOptions::new()), vec!["k"]);
        assert_eq!(keys_of(&second, &ListOptions::new()), vec!["k", "only"]);

        block_on(first.delete("k")).unwrap();
        assert_eq!(block_on(second.get("k")).unwrap().expose_secret(), "two");
    }

    #[test]
    fn namespaces_nest_with_a_dot() {
        let recorder = Arc::new(Recorder::default());
        let outer: Arc<dyn CredentialProvider> = Arc::new(wrap(&recorder, "a"));
        let inner = NamespacedCredentialStore::new(outer, "b").unwrap();
        block_on(inner.set("key", &SecretString::new("v"))).unwrap();
        assert_eq!(recorder.keys(), vec!["a.b.key".to_owned()]);
        assert_eq!(block_on(inner.get("key")).unwrap().expose_secret(), "v");
        assert!(block_on(inner.exists("key")).unwrap());
        assert_eq!(keys_of(&inner, &ListOptions::new()), vec!["key"]);
        assert_eq!(inner.namespace(), "b");
    }

    #[test]
    fn constructor_rejects_invalid_namespaces_without_echoing() {
        let recorder: Arc<dyn CredentialProvider> = Arc::new(Recorder::default());
        let error = NamespacedCredentialStore::new(Arc::clone(&recorder), "").unwrap_err();
        assert_eq!(
            error,
            CredentialStoreError::NamespaceInvalid { reason: "empty" }
        );
        let bad = format!("{SENTINEL}.x");
        let error = NamespacedCredentialStore::new(Arc::clone(&recorder), bad).unwrap_err();
        assert_eq!(
            error,
            CredentialStoreError::NamespaceInvalid {
                reason: "contains a dot"
            }
        );
        assert!(!error.to_string().contains(SENTINEL));
        assert!(!format!("{error:?}").contains(SENTINEL));
    }

    #[test]
    fn debug_shows_the_namespace_only_and_no_values() {
        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        block_on(store.set("k", &SecretString::new(SENTINEL))).unwrap();
        let debug = format!("{store:?}");
        assert!(debug.contains("ns"));
        assert!(!debug.contains(SENTINEL));
        assert!(!debug.contains("ns.k"));
        assert!(!format!("{store:#?}").contains(SENTINEL));

        let error = block_on(store.set("", &SecretString::new(SENTINEL))).unwrap_err();
        assert!(!error.to_string().contains(SENTINEL));
        assert!(!format!("{error:?}").contains(SENTINEL));
    }

    #[test]
    fn conditional_set_is_unsupported_over_a_plain_provider_and_forwards_over_memory() {
        use crate::credentials::memory::MemoryCredentialProvider;
        use crate::credentials::provider::{
            is_conditional_set_conflict, is_conditional_set_not_supported,
        };

        let recorder = Arc::new(Recorder::default());
        let plain = wrap(&recorder, "ns");
        assert!(!plain.supports_conditional_set());
        let old = SecretString::new("old");
        let new = SecretString::new(SENTINEL);
        let error = block_on(plain.set_if_equals("k", &old, &new)).unwrap_err();
        assert!(is_conditional_set_not_supported(&error));
        assert!(recorder.calls().is_empty());
        assert!(recorder.keys().is_empty());

        let memory = Arc::new(MemoryCredentialProvider::new());
        let store = NamespacedCredentialStore::new(
            Arc::clone(&memory) as Arc<dyn CredentialProvider>,
            "ns",
        )
        .unwrap();
        assert!(store.supports_conditional_set());
        block_on(store.set("k", &old)).unwrap();
        let stale = SecretString::new("stale");
        let error = block_on(store.set_if_equals("k", &stale, &new)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        block_on(store.set_if_equals("k", &old, &new)).unwrap();
        assert_eq!(
            block_on(memory.get("ns.k")).unwrap().expose_secret(),
            SENTINEL
        );
        assert_eq!(
            block_on(store.set_if_equals("", &old, &new)),
            Err(CredentialStoreError::InvalidKey { reason: "empty" })
        );
    }

    #[test]
    fn the_bare_key_limit_is_the_wrapped_limit_less_the_prefix() {
        use crate::credentials::key::{MAX_KEY_BYTES, MAX_NAMESPACE_BYTES};

        let recorder = Arc::new(Recorder::default());
        let store = wrap(&recorder, "ns");
        let limit = MAX_KEY_BYTES - "ns.".len();
        assert_eq!(store.max_key_bytes(), limit);

        // At the limit the qualified key is exactly the wrapped limit.
        let at = "k".repeat(limit);
        block_on(store.set(&at, &SecretString::new("v"))).unwrap();
        assert_eq!(block_on(store.get(&at)).unwrap().expose_secret(), "v");
        assert!(block_on(store.exists(&at)).unwrap());
        assert_eq!(recorder.keys(), vec![format!("ns.{at}")]);
        assert_eq!(recorder.keys()[0].len(), MAX_KEY_BYTES);
        block_on(store.delete(&at)).unwrap();
        recorder.calls.lock().unwrap().clear();

        // One byte over: rejected by the view itself, the wrapped provider is
        // never called, with the contract's per-operation results.
        let over = "k".repeat(limit + 1);
        assert_eq!(
            block_on(store.set(&over, &SecretString::new("v"))),
            Err(CredentialStoreError::InvalidKey { reason: "too long" })
        );
        assert_eq!(
            block_on(store.get(&over)),
            Err(CredentialStoreError::NotFound { key: over.clone() })
        );
        assert!(block_on(store.delete(&over)).is_ok());
        assert!(!block_on(store.exists(&over)).unwrap());
        assert!(recorder.calls().is_empty());

        // The longest namespace still leaves 767 bytes.
        let widest = wrap(&recorder, &"n".repeat(MAX_NAMESPACE_BYTES));
        assert_eq!(widest.max_key_bytes(), 767);

        // Nesting subtracts every prefix.
        let outer: Arc<dyn CredentialProvider> = Arc::new(wrap(&recorder, "a"));
        let inner = NamespacedCredentialStore::new(outer, "b").unwrap();
        assert_eq!(inner.max_key_bytes(), MAX_KEY_BYTES - "a.b.".len());
        let at = "k".repeat(inner.max_key_bytes());
        block_on(inner.set(&at, &SecretString::new("v"))).unwrap();
        assert_eq!(
            block_on(inner.set(&format!("{at}k"), &SecretString::new("v"))),
            Err(CredentialStoreError::InvalidKey { reason: "too long" })
        );
    }

    #[test]
    fn constructor_rejects_an_overlong_namespace_without_echoing() {
        use crate::credentials::key::MAX_NAMESPACE_BYTES;

        let recorder: Arc<dyn CredentialProvider> = Arc::new(Recorder::default());
        let long = format!("{SENTINEL}{}", "n".repeat(MAX_NAMESPACE_BYTES));
        let error = NamespacedCredentialStore::new(recorder, long).unwrap_err();
        assert_eq!(
            error,
            CredentialStoreError::NamespaceInvalid { reason: "too long" }
        );
        assert!(!error.to_string().contains(SENTINEL));
        assert!(!format!("{error:?}").contains(SENTINEL));
    }

    #[test]
    fn is_send_sync_and_dyn_usable() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NamespacedCredentialStore>();
        let recorder = Arc::new(Recorder::default());
        let _provider: Arc<dyn CredentialProvider> = Arc::new(wrap(&recorder, "ns"));
    }
}

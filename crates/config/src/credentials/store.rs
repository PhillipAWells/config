//! The namespace registry facade.
//!
//! [`CredentialStore`] holds at most one [`CredentialProvider`] per namespace.
//! The data methods are shortcuts on the default namespace; for any other
//! namespace take a handle with [`CredentialStore::provider`]. The registry
//! lock is held only for a lookup or an insert, never across an await.

use core::fmt;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::credentials::error::CredentialStoreError;
use crate::credentials::key::DEFAULT_NAMESPACE;
use crate::credentials::provider::{CredentialProvider, ListOptions};
use crate::credentials::secret::SecretString;
use crate::credentials::stats::{Counters, CredentialStats, Op};

type Providers = BTreeMap<String, Arc<dyn CredentialProvider>>;

/// A registry holding at most one provider per namespace.
///
/// Any string is a valid registry label, including `""` (the default
/// namespace) and labels with dots. A namespace here is only a registry
/// label that selects a provider; it does not change the keys. The key
/// prefix of [`NamespacedCredentialStore`](crate::credentials::NamespacedCredentialStore)
/// is a different thing: that namespace is validated (non-empty, no dot) and
/// prepended to every key. Registrations are permanent for the life
/// of the instance; there is no unregister.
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
/// use pawells_config::credentials::{CredentialFuture, CredentialProvider, ListOptions};
/// use pawells_config::credentials::SecretString;
/// use pawells_config::credentials::CredentialStore;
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
/// let store = CredentialStore::new();
/// assert!(store.default_provider().is_err());
/// store.register_provider(Arc::new(Empty)).unwrap();
/// assert!(store.register_provider(Arc::new(Empty)).is_err());
///
/// let mut future = pin!(store.exists("api"));
/// let mut cx = Context::from_waker(Waker::noop());
/// assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(Ok(false))));
/// ```
pub struct CredentialStore {
    /// A read-write lock: lookups, the common case, share it; only a
    /// registration takes it exclusively.
    providers: RwLock<Providers>,
    /// Operation counters read by [`CredentialStore::stats`].
    counters: Counters,
}

impl CredentialStore {
    /// Creates an empty registry.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// assert!(CredentialStore::new().provider("prod").is_err());
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            providers: RwLock::new(BTreeMap::new()),
            counters: Counters::new(),
        }
    }

    /// Returns a snapshot of the operation counters.
    ///
    /// Counts the registry's data shortcuts (`get`, `set`, `delete`, `exists`,
    /// `list`) and provider registrations by outcome, and failures by
    /// [`CredentialErrorCode`](crate::credentials::CredentialErrorCode). The snapshot
    /// holds no key, namespace or value.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// assert_eq!(CredentialStore::new().stats().registrations.ok, 0);
    /// ```
    #[must_use]
    pub fn stats(&self) -> CredentialStats {
        self.counters.snapshot()
    }

    /// Locks the registry for a lookup, recovering a poisoned lock. The
    /// registry stays consistent because every critical section is a single
    /// map operation.
    fn read(&self) -> RwLockReadGuard<'_, Providers> {
        self.providers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Locks the registry for a registration, recovering a poisoned lock as
    /// [`read`](Self::read) does.
    fn write(&self) -> RwLockWriteGuard<'_, Providers> {
        self.providers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers `provider` for the default namespace.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderAlreadyRegistered`] when the default
    /// namespace already has a provider.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use pawells_config::credentials::CredentialProvider;
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// # fn demo(provider: Arc<dyn CredentialProvider>) {
    /// let store = CredentialStore::new();
    /// store.register_provider(provider).unwrap();
    /// assert!(store.default_provider().is_ok());
    /// # }
    /// ```
    pub fn register_provider(
        &self,
        provider: Arc<dyn CredentialProvider>,
    ) -> Result<(), CredentialStoreError> {
        self.register_provider_in(DEFAULT_NAMESPACE, provider)
    }

    /// Registers `provider` under the registry label `namespace`.
    ///
    /// Any string is accepted, including `""` and labels with dots.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderAlreadyRegistered`] when the namespace
    /// already has a provider.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use pawells_config::credentials::CredentialProvider;
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// # fn demo(provider: Arc<dyn CredentialProvider>) {
    /// let store = CredentialStore::new();
    /// store.register_provider_in("prod", provider).unwrap();
    /// assert!(store.provider("prod").is_ok());
    /// # }
    /// ```
    pub fn register_provider_in(
        &self,
        namespace: impl Into<String>,
        provider: Arc<dyn CredentialProvider>,
    ) -> Result<(), CredentialStoreError> {
        let namespace = namespace.into();
        let result = match self.write().entry(namespace) {
            Entry::Occupied(entry) => Err(CredentialStoreError::ProviderAlreadyRegistered {
                namespace: entry.key().clone(),
            }),
            Entry::Vacant(entry) => {
                entry.insert(provider);
                Ok(())
            }
        };
        self.counters.record(Op::Register, result)
    }

    /// Returns a handle to the provider registered for `namespace`.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] when the namespace has
    /// no provider; the error renders the default namespace as `(default)`.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// let error = CredentialStore::new().provider("").err().unwrap();
    /// assert!(error.to_string().contains("(default)"));
    /// ```
    pub fn provider(
        &self,
        namespace: &str,
    ) -> Result<Arc<dyn CredentialProvider>, CredentialStoreError> {
        self.read().get(namespace).cloned().ok_or_else(|| {
            CredentialStoreError::ProviderNotRegistered {
                namespace: namespace.to_owned(),
            }
        })
    }

    /// Returns a handle to the provider of the default namespace.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] when none is registered.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialStore;
    ///
    /// assert!(CredentialStore::new().default_provider().is_err());
    /// ```
    pub fn default_provider(&self) -> Result<Arc<dyn CredentialProvider>, CredentialStoreError> {
        self.provider(DEFAULT_NAMESPACE)
    }

    /// Reads a credential from the default namespace.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] without a default
    /// provider; otherwise the provider's errors.
    pub async fn get(&self, key: &str) -> Result<SecretString, CredentialStoreError> {
        // The guard is dropped inside `default_provider`; only the Arc is awaited on.
        let result = match self.default_provider() {
            Ok(provider) => provider.get(key).await,
            Err(err) => Err(err),
        };
        self.counters.record(Op::Get, result)
    }

    /// Stores a credential in the default namespace.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] without a default
    /// provider; otherwise the provider's errors.
    pub async fn set(&self, key: &str, value: &SecretString) -> Result<(), CredentialStoreError> {
        let result = match self.default_provider() {
            Ok(provider) => provider.set(key, value).await,
            Err(err) => Err(err),
        };
        self.counters.record(Op::Set, result)
    }

    /// Deletes a credential from the default namespace (idempotent).
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] without a default
    /// provider; otherwise the provider's errors.
    pub async fn delete(&self, key: &str) -> Result<(), CredentialStoreError> {
        let result = match self.default_provider() {
            Ok(provider) => provider.delete(key).await,
            Err(err) => Err(err),
        };
        self.counters.record(Op::Delete, result)
    }

    /// Whether the default namespace holds a credential under `key`.
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] without a default
    /// provider; otherwise the provider's errors.
    pub async fn exists(&self, key: &str) -> Result<bool, CredentialStoreError> {
        let result = match self.default_provider() {
            Ok(provider) => provider.exists(key).await,
            Err(err) => Err(err),
        };
        self.counters.record(Op::Exists, result)
    }

    /// Lists keys of the default namespace per [`ListOptions`].
    ///
    /// # Errors
    ///
    /// [`CredentialStoreError::ProviderNotRegistered`] without a default
    /// provider; otherwise the provider's errors.
    pub async fn list(&self, options: &ListOptions) -> Result<Vec<String>, CredentialStoreError> {
        let result = match self.default_provider() {
            Ok(provider) => provider.list(options).await,
            Err(err) => Err(err),
        };
        self.counters.record(Op::List, result)
    }
}

impl Default for CredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CredentialStore {
    /// Lists the registered namespace labels only.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let labels: Vec<String> = self.read().keys().cloned().collect();
        f.debug_struct("CredentialStore")
            .field("namespaces", &labels)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::future::{Future, ready};
    use std::pin::{Pin, pin};
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    use crate::test_support::block_on;

    use super::*;
    use crate::credentials::provider::CredentialFuture;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

    /// Returns `Pending` once, then `Ready`.
    struct PendOnce(bool);

    impl Future for PendOnce {
        type Output = ();

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
            let this = self.get_mut();
            if this.0 {
                Poll::Ready(())
            } else {
                this.0 = true;
                Poll::Pending
            }
        }
    }

    /// Map-backed provider; `get` can be made to pend once.
    #[derive(Default)]
    struct Double {
        map: Mutex<BTreeMap<String, SecretString>>,
        pend_get: bool,
    }

    impl Double {
        fn with(key: &str, value: &str) -> Arc<Self> {
            let double = Self::default();
            double
                .map
                .lock()
                .unwrap()
                .insert(key.to_owned(), SecretString::new(value));
            Arc::new(double)
        }
    }

    impl CredentialProvider for Double {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            let pend = self.pend_get;
            Box::pin(async move {
                if pend {
                    PendOnce(false).await;
                }
                self.map.lock().unwrap().get(key).cloned().ok_or_else(|| {
                    CredentialStoreError::NotFound {
                        key: key.to_owned(),
                    }
                })
            })
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            self.map
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.clone());
            Box::pin(ready(Ok(())))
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

    fn double() -> Arc<dyn CredentialProvider> {
        Arc::new(Double::default())
    }

    #[test]
    fn duplicate_registration_is_an_error() {
        let store = CredentialStore::new();
        store.register_provider(double()).unwrap();
        assert_eq!(
            store.register_provider(double()),
            Err(CredentialStoreError::ProviderAlreadyRegistered {
                namespace: String::new()
            })
        );
        store.register_provider_in("prod", double()).unwrap();
        let error = store.register_provider_in("prod", double()).unwrap_err();
        assert_eq!(
            error,
            CredentialStoreError::ProviderAlreadyRegistered {
                namespace: "prod".into()
            }
        );
    }

    #[test]
    fn duplicate_registration_keeps_the_first_provider() {
        let store = CredentialStore::new();
        store.register_provider(Double::with("k", "first")).unwrap();
        store
            .register_provider(Double::with("k", "second"))
            .unwrap_err();
        assert_eq!(block_on(store.get("k")).unwrap().expose_secret(), "first");
    }

    #[test]
    fn missing_provider_renders_default_label() {
        let store = CredentialStore::new();
        let error = store.provider("").err().unwrap();
        assert_eq!(
            error,
            CredentialStoreError::ProviderNotRegistered {
                namespace: String::new()
            }
        );
        assert!(error.to_string().contains("(default)"));
        assert!(store.default_provider().is_err());

        let error = store.provider("prod").err().unwrap();
        assert!(error.to_string().contains("\"prod\""));
    }

    #[test]
    fn shortcuts_without_default_provider_fail() {
        let store = CredentialStore::new();
        let not_registered = CredentialStoreError::ProviderNotRegistered {
            namespace: String::new(),
        };
        assert_eq!(block_on(store.get("k")), Err(not_registered.clone()));
        assert_eq!(
            block_on(store.set("k", &SecretString::new("v"))),
            Err(not_registered.clone())
        );
        assert_eq!(block_on(store.delete("k")), Err(not_registered.clone()));
        assert_eq!(block_on(store.exists("k")), Err(not_registered.clone()));
        assert_eq!(
            block_on(store.list(&ListOptions::new())),
            Err(not_registered)
        );
    }

    #[test]
    fn shortcuts_delegate_to_the_default_provider() {
        let store = CredentialStore::new();
        store.register_provider(double()).unwrap();

        assert!(!block_on(store.exists("a")).unwrap());
        block_on(store.set("a", &SecretString::new(SENTINEL))).unwrap();
        block_on(store.set("b", &SecretString::new(""))).unwrap();
        assert!(block_on(store.exists("a")).unwrap());
        assert_eq!(block_on(store.get("a")).unwrap().expose_secret(), SENTINEL);
        assert_eq!(block_on(store.get("b")).unwrap().expose_secret(), "");
        assert_eq!(
            block_on(store.list(&ListOptions::new())).unwrap(),
            vec!["a".to_owned(), "b".to_owned()]
        );
        assert_eq!(
            block_on(store.list(&ListOptions::new().with_skip(1).with_limit(1))).unwrap(),
            vec!["b".to_owned()]
        );
        block_on(store.delete("a")).unwrap();
        block_on(store.delete("a")).unwrap();
        assert_eq!(
            block_on(store.get("a")),
            Err(CredentialStoreError::NotFound { key: "a".into() })
        );
    }

    #[test]
    fn shortcuts_use_only_the_default_namespace() {
        let store = CredentialStore::new();
        store
            .register_provider_in("prod", Double::with("k", "v"))
            .unwrap();
        assert!(block_on(store.exists("k")).is_err());
    }

    #[test]
    fn provider_handle_is_usable_for_other_namespaces() {
        let store = CredentialStore::new();
        store.register_provider(double()).unwrap();
        store
            .register_provider_in("prod", Double::with("api", "prod-value"))
            .unwrap();

        let prod = store.provider("prod").unwrap();
        assert_eq!(
            block_on(prod.get("api")).unwrap().expose_secret(),
            "prod-value"
        );
        block_on(prod.set("other", &SecretString::new("x"))).unwrap();
        assert!(block_on(prod.exists("other")).unwrap());
        // The default namespace is isolated from the handle's namespace.
        assert!(!block_on(store.exists("api")).unwrap());
        // A second handle is the same provider.
        let again = store.provider("prod").unwrap();
        assert!(Arc::ptr_eq(&prod, &again));
    }

    #[test]
    fn labels_with_dots_and_empty_are_accepted() {
        let store = CredentialStore::new();
        for label in ["", "a.b", ".", "a.", ".a", "ключ", "a/b"] {
            store.register_provider_in(label, double()).unwrap();
        }
        for label in ["", "a.b", ".", "a.", ".a", "ключ", "a/b"] {
            assert!(store.provider(label).is_ok(), "{label:?}");
        }
        assert!(store.provider("a").is_err());
        // `register_provider` is the empty label.
        assert!(store.register_provider(double()).is_err());
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let store = Arc::new(CredentialStore::new());
        store.register_provider_in("kept", double()).unwrap();

        let poisoner = Arc::clone(&store);
        let result = std::thread::spawn(move || {
            let _guard = poisoner.providers.write().unwrap();
            panic!("poison the registry");
        })
        .join();
        assert!(result.is_err());
        assert!(store.providers.is_poisoned());

        assert!(store.provider("kept").is_ok());
        store.register_provider_in("after", double()).unwrap();
        assert!(store.provider("after").is_ok());
        assert!(format!("{store:?}").contains("after"));
    }

    #[test]
    fn lookups_share_the_registry_lock() {
        let store = CredentialStore::new();
        store.register_provider_in("kept", double()).unwrap();
        // A lookup while another read guard is alive does not block.
        let held = store.read();
        assert!(store.provider("kept").is_ok());
        assert!(format!("{store:?}").contains("kept"));
        drop(held);
        store.register_provider_in("after", double()).unwrap();
        assert!(store.provider("after").is_ok());
    }

    #[test]
    fn lock_is_not_held_across_an_await() {
        let store = CredentialStore::new();
        let slow = Double {
            pend_get: true,
            ..Double::default()
        };
        slow.map
            .lock()
            .unwrap()
            .insert("k".to_owned(), SecretString::new("v"));
        store.register_provider(Arc::new(slow)).unwrap();

        let mut future = pin!(store.get("k"));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());

        // The get future is suspended mid-await; registering from the same
        // thread would deadlock if the registry guard were still held.
        store.register_provider_in("other", double()).unwrap();
        assert!(store.provider("other").is_ok());
        assert!(store.default_provider().is_ok());

        match future.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(value)) => assert_eq!(value.expose_secret(), "v"),
            other => panic!("expected ready value, got {other:?}"),
        }
    }

    #[test]
    fn debug_lists_labels_only() {
        let store = CredentialStore::new();
        assert_eq!(
            format!("{:?}", CredentialStore::new()),
            "CredentialStore { namespaces: [] }"
        );
        store
            .register_provider(Double::with(SENTINEL, SENTINEL))
            .unwrap();
        store
            .register_provider_in("prod", Double::with(SENTINEL, SENTINEL))
            .unwrap();
        let compact = format!("{store:?}");
        let pretty = format!("{store:#?}");
        for text in [&compact, &pretty] {
            assert!(text.contains("prod"));
            assert!(!text.contains(SENTINEL));
        }
        assert_eq!(compact, "CredentialStore { namespaces: [\"\", \"prod\"] }");
    }

    #[test]
    fn default_equals_new() {
        let store = CredentialStore::default();
        assert!(store.default_provider().is_err());
    }

    #[test]
    fn store_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CredentialStore>();
        assert_send_sync::<Arc<CredentialStore>>();
    }
}

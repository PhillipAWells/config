//! The in-memory configuration provider.
//!
//! [`MemoryProvider`] holds its values in a map behind a lock. It is meant for
//! tests and for programmatic layering: seed it with [`MemoryProvider::with`],
//! register it with a manager, and inspect what a save wrote through
//! [`MemoryProvider::saved`].
//!
//! # Example
//!
//! ```
//! use pawells_config::error::ProviderError;
//! use pawells_config::memory::MemoryProvider;
//! use pawells_config::provider::{ConfigProvider, SaveEntry, SaveMode};
//! use pawells_config::value::ConfigValue;
//!
//! let provider = MemoryProvider::new("test").with("APP_PORT", ConfigValue::Int(8080));
//! let loaded = provider.load()?;
//! assert_eq!(loaded.get("APP_PORT"), Some(&ConfigValue::Int(8080)));
//!
//! let entry = SaveEntry::new("APP_PORT", "", "APP_PORT", Some(ConfigValue::Int(1)), false, None);
//! provider.save(&[entry.clone()], SaveMode::Snapshot)?;
//! assert_eq!(provider.saved(), vec![entry]);
//! # Ok::<(), ProviderError>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard};

use crate::error::ProviderError;
use crate::provider::{ConfigProvider, SaveEntry, SaveMode};
use crate::value::ConfigValue;

#[derive(Default)]
struct State {
    values: BTreeMap<String, ConfigValue>,
    saved: Vec<SaveEntry>,
    saved_mode: Option<SaveMode>,
}

/// A [`ConfigProvider`] that keeps its values in memory.
///
/// It is `Send + Sync`: the state sits behind a [`Mutex`], and a poisoned lock
/// is recovered rather than propagated, so no method panics.
///
/// `save` never fails and never touches the loaded values; it only records the
/// entries and mode of the most recent call, which [`MemoryProvider::saved`] and
/// [`MemoryProvider::saved_mode`] return. The [`fmt::Debug`] output shows the
/// name and counts only, never values.
///
/// # Example
///
/// ```
/// use pawells_config::memory::MemoryProvider;
/// use pawells_config::value::ConfigValue;
///
/// let provider = MemoryProvider::new("test");
/// provider.insert("A", ConfigValue::Bool(true));
/// provider.insert("A", ConfigValue::Bool(false));
/// assert_eq!(provider.value("A"), Some(ConfigValue::Bool(false)));
/// ```
pub struct MemoryProvider {
    name: String,
    state: Mutex<State>,
}

impl MemoryProvider {
    /// Creates an empty provider called `name`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            state: Mutex::new(State::default()),
        }
    }

    /// Seeds `key` with `value` and returns the provider; a later seed of the
    /// same key replaces the earlier one.
    #[must_use]
    pub fn with(self, key: impl Into<String>, value: ConfigValue) -> Self {
        self.insert(key, value);
        self
    }

    /// Sets `key` to `value`, replacing any existing value.
    pub fn insert(&self, key: impl Into<String>, value: ConfigValue) {
        self.lock().values.insert(key.into(), value);
    }

    /// Returns a clone of the value stored for `key`, if any.
    #[must_use]
    pub fn value(&self, key: &str) -> Option<ConfigValue> {
        self.lock().values.get(key).cloned()
    }

    /// Returns the entries received by the most recent `save`, in order.
    ///
    /// Empty until `save` has been called.
    #[must_use]
    pub fn saved(&self) -> Vec<SaveEntry> {
        self.lock().saved.clone()
    }

    /// Returns the mode of the most recent `save`, or `None` before any save.
    #[must_use]
    pub fn saved_mode(&self) -> Option<SaveMode> {
        self.lock().saved_mode
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl fmt::Debug for MemoryProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("MemoryProvider")
            .field("name", &self.name)
            .field("values", &state.values.len())
            .field("saved", &state.saved.len())
            .finish()
    }
}

impl ConfigProvider for MemoryProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
        Ok(self.lock().values.clone())
    }

    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError> {
        let mut state = self.lock();
        state.saved = entries.to_vec();
        state.saved_mode = Some(mode);
        Ok(())
    }
}

/// The live-read view of the same store.
///
/// `get` returns an already-complete future holding a clone of the stored value
/// (`Ok(None)` for an absent key). `set` stores the written value under its key,
/// replacing any existing one, and never fails. A `MemoryProvider` is a test and
/// reference store, so a secret write is stored as received.
///
/// The inherent helpers are `insert` and `value` (with the builder `with`), so
/// `get` and `set` are always the live trait methods, callable on a concrete
/// value or through `Arc<dyn LiveConfigProvider>`. Both [`ConfigProvider`] and
/// [`LiveConfigProvider`](crate::live::LiveConfigProvider) declare `name`, so
/// `name` needs a qualified call (`ConfigProvider::name(&provider)`) when both
/// traits are in scope.
///
/// # Example
///
/// ```
/// use std::future::Future;
/// use std::pin::pin;
/// use std::sync::Arc;
/// use std::task::{Context, Poll, Waker};
///
/// use pawells_config::live::{LiveConfigProvider, LiveWrite};
/// use pawells_config::memory::MemoryProvider;
/// use pawells_config::value::ConfigValue;
///
/// let provider: Arc<dyn LiveConfigProvider> = Arc::new(MemoryProvider::new("test"));
/// let value = ConfigValue::Int(8080);
/// let mut cx = Context::from_waker(Waker::noop());
///
/// let mut write = pin!(provider.set(LiveWrite::new("APP_PORT", &value, false)));
/// assert!(matches!(write.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
///
/// let mut read = pin!(provider.get("APP_PORT"));
/// let Poll::Ready(result) = read.as_mut().poll(&mut cx) else {
///     panic!("the future is already complete");
/// };
/// assert_eq!(result, Ok(Some(ConfigValue::Int(8080))));
/// ```
impl crate::live::LiveConfigProvider for MemoryProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn get<'a>(&'a self, key: &'a str) -> crate::live::LiveFuture<'a, Option<ConfigValue>> {
        let found = self.lock().values.get(key).cloned();
        Box::pin(std::future::ready(Ok(found)))
    }

    fn set<'a>(&'a self, write: crate::live::LiveWrite<'a>) -> crate::live::LiveFuture<'a, ()> {
        self.lock()
            .values
            .insert(write.key.to_owned(), write.value.clone());
        Box::pin(std::future::ready(Ok(())))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;

    fn entry(key: &str, value: i64) -> SaveEntry {
        SaveEntry::new(key, "", key, Some(ConfigValue::Int(value)), false, None)
    }

    #[test]
    fn load_returns_seeded_values_sorted() {
        let provider = MemoryProvider::new("m")
            .with("B", ConfigValue::Int(2))
            .with("A", ConfigValue::Int(1))
            .with("C", ConfigValue::Int(3));
        let loaded = provider.load().unwrap();
        let keys: Vec<&str> = loaded.keys().map(String::as_str).collect();
        assert_eq!(keys, ["A", "B", "C"]);
        assert_eq!(loaded.get("B"), Some(&ConfigValue::Int(2)));
        assert_eq!(provider.name(), "m");
    }

    #[test]
    fn set_overrides_existing_value() {
        let provider = MemoryProvider::new("m").with("A", ConfigValue::Int(1));
        provider.insert("A", ConfigValue::Int(9));
        assert_eq!(provider.value("A"), Some(ConfigValue::Int(9)));
        assert_eq!(
            provider.load().unwrap().get("A"),
            Some(&ConfigValue::Int(9))
        );
        assert_eq!(provider.value("missing"), None);
    }

    #[test]
    fn save_records_entries_in_order_and_mode() {
        let provider = MemoryProvider::new("m");
        assert!(provider.saved().is_empty());
        assert_eq!(provider.saved_mode(), None);
        let entries = [entry("Z", 1), entry("A", 2)];
        provider.save(&entries, SaveMode::Template).unwrap();
        assert_eq!(provider.saved(), entries.to_vec());
        assert_eq!(provider.saved_mode(), Some(SaveMode::Template));
        provider.save(&[entry("Q", 3)], SaveMode::Snapshot).unwrap();
        assert_eq!(provider.saved(), vec![entry("Q", 3)]);
        assert_eq!(provider.saved_mode(), Some(SaveMode::Snapshot));
        assert!(provider.load().unwrap().is_empty());
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let provider = Arc::new(MemoryProvider::new("m").with("A", ConfigValue::Int(1)));
        let clone = Arc::clone(&provider);
        let result = thread::spawn(move || {
            let _guard = clone.state.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(result.is_err());
        assert!(provider.state.is_poisoned());

        provider.insert("B", ConfigValue::Int(2));
        assert_eq!(provider.load().unwrap().len(), 2);
        provider.save(&[entry("A", 1)], SaveMode::Snapshot).unwrap();
        assert_eq!(provider.saved().len(), 1);
        assert!(format!("{provider:?}").contains("MemoryProvider"));
    }

    #[test]
    fn usable_as_dyn_provider() {
        let provider = MemoryProvider::new("dyn").with("A", ConfigValue::Bool(true));
        let dynamic: &dyn ConfigProvider = &provider;
        assert_eq!(dynamic.name(), "dyn");
        assert_eq!(
            dynamic.load().unwrap().get("A"),
            Some(&ConfigValue::Bool(true))
        );
        dynamic.save(&[entry("A", 1)], SaveMode::Template).unwrap();
        assert_eq!(provider.saved().len(), 1);
    }

    #[test]
    fn debug_hides_values() {
        let provider =
            MemoryProvider::new("m").with("A", ConfigValue::String("hunter2".to_owned()));
        assert!(!format!("{provider:?}").contains("hunter2"));
    }

    #[test]
    fn is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<MemoryProvider>();
    }

    mod live {
        use std::pin::pin;
        use std::sync::Arc;
        use std::task::{Context, Poll, Waker};

        use crate::test_support::block_on;

        use crate::live::{LiveConfigProvider, LiveWrite};
        use crate::memory::MemoryProvider;
        use crate::provider::ConfigProvider;
        use crate::value::ConfigValue;

        fn live(provider: MemoryProvider) -> Arc<dyn LiveConfigProvider> {
            Arc::new(provider)
        }

        #[test]
        fn get_returns_seeded_value() {
            let provider = live(MemoryProvider::new("m").with("A", ConfigValue::Int(1)));
            assert_eq!(provider.name(), "m");
            assert_eq!(block_on(provider.get("A")), Ok(Some(ConfigValue::Int(1))));
        }

        #[test]
        fn absent_key_is_none() {
            let provider = live(MemoryProvider::new("m"));
            assert_eq!(block_on(provider.get("missing")), Ok(None));
        }

        #[test]
        fn set_then_get_round_trips_and_replaces() {
            let provider = live(MemoryProvider::new("m"));
            let first = ConfigValue::Int(1);
            let second = ConfigValue::String("two".to_owned());
            block_on(provider.set(LiveWrite::new("K", &first, false))).unwrap();
            assert_eq!(block_on(provider.get("K")), Ok(Some(first)));
            block_on(provider.set(LiveWrite::new("K", &second, false))).unwrap();
            assert_eq!(block_on(provider.get("K")), Ok(Some(second)));
        }

        #[test]
        fn secret_write_is_stored_as_received() {
            let memory = MemoryProvider::new("m");
            let value = ConfigValue::String("hunter2".to_owned());
            block_on(LiveConfigProvider::set(
                &memory,
                LiveWrite::new("PW", &value, true),
            ))
            .unwrap();
            assert_eq!(memory.value("PW"), Some(value));
        }

        #[test]
        fn dual_impl_shares_one_store() {
            let memory = MemoryProvider::new("dual").with("A", ConfigValue::Bool(true));
            let sync: &dyn ConfigProvider = &memory;
            let asynchronous: &dyn LiveConfigProvider = &memory;
            assert_eq!(sync.name(), "dual");
            assert_eq!(asynchronous.name(), "dual");

            let value = ConfigValue::Int(5);
            block_on(asynchronous.set(LiveWrite::new("B", &value, false))).unwrap();
            let loaded = sync.load().unwrap();
            assert_eq!(loaded.get("A"), Some(&ConfigValue::Bool(true)));
            assert_eq!(loaded.get("B"), Some(&ConfigValue::Int(5)));
            assert_eq!(
                block_on(asynchronous.get("A")),
                Ok(Some(ConfigValue::Bool(true)))
            );
        }

        #[test]
        fn futures_complete_on_first_poll() {
            let provider = live(MemoryProvider::new("m").with("A", ConfigValue::Int(1)));
            let mut cx = Context::from_waker(Waker::noop());
            let value = ConfigValue::Int(2);

            let mut read = pin!(provider.get("A"));
            assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
            let mut write = pin!(provider.set(LiveWrite::new("B", &value, false)));
            assert!(matches!(write.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        }

        #[test]
        fn debug_still_hides_values() {
            let memory = MemoryProvider::new("m");
            let value = ConfigValue::String("hunter2".to_owned());
            block_on(LiveConfigProvider::set(
                &memory,
                LiveWrite::new("PW", &value, false),
            ))
            .unwrap();
            assert!(!format!("{memory:?}").contains("hunter2"));
        }

        #[test]
        fn live_provider_is_send_and_sync() {
            fn assert_send_sync<T: Send + Sync + ?Sized>() {}
            assert_send_sync::<MemoryProvider>();
            assert_send_sync::<Arc<dyn LiveConfigProvider>>();
        }
    }
}

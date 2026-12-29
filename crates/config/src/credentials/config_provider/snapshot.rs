//! The boot-time snapshot: a synchronous `ConfigProvider` over plain data.

use std::collections::BTreeMap;
use std::fmt;

use crate::error::ProviderError;
use crate::provider::{ConfigProvider, SaveEntry, SaveMode};
use crate::value::ConfigValue;

use crate::credentials::config_provider::provider::PROVIDER_ID;

/// A point-in-time copy of the allowlisted credentials as configuration values.
///
/// Built by [`CredentialConfigProvider::snapshot`](crate::credentials::CredentialConfigProvider::snapshot);
/// register it with `ConfigManager::register_provider`. `load` returns a copy
/// of the map and `save` is `Unsupported`. `Debug` prints the name and the key
/// count, never a value.
///
/// # Plaintext copies
///
/// The snapshot holds the credentials as plain `ConfigValue::String` text, and
/// every [`load`](ConfigProvider::load) duplicates that text into the returned
/// map, because `ConfigProvider::load` must return an owned map. Neither the
/// snapshot's text nor the copies are zeroized when dropped: `pawells-config` has
/// no secret-typed value yet. To keep the number of copies down the type does
/// not implement `Clone`; drop a snapshot once it is registered.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// # fn block_on<F: Future>(f: F) -> F::Output { let mut f = std::pin::pin!(f); let mut cx = std::task::Context::from_waker(std::task::Waker::noop()); loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } } }
/// use pawells_config::provider::ConfigProvider;
/// use pawells_config::credentials::CredentialConfigProvider;
/// use pawells_config::credentials::MemoryCredentialProvider;
///
/// let provider = CredentialConfigProvider::new(
///     "secrets",
///     Arc::new(MemoryCredentialProvider::new()),
///     "app",
/// )?;
/// let snapshot = block_on(provider.snapshot())?;
/// assert_eq!(snapshot.name(), "secrets");
/// assert!(snapshot.load()?.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct CredentialSnapshot {
    name: String,
    values: BTreeMap<String, ConfigValue>,
}

impl CredentialSnapshot {
    pub(crate) fn new(name: String, values: BTreeMap<String, ConfigValue>) -> Self {
        Self { name, values }
    }

    /// The number of keys the snapshot holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the snapshot holds no key.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl ConfigProvider for CredentialSnapshot {
    fn name(&self) -> &str {
        &self.name
    }

    /// Returns a copy of the loaded values; the copy duplicates the plaintext
    /// and is not zeroized (see [`CredentialSnapshot`]).
    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
        Ok(self.values.clone())
    }

    fn save(&self, _entries: &[SaveEntry], _mode: SaveMode) -> Result<(), ProviderError> {
        Err(ProviderError::Unsupported {
            provider: PROVIDER_ID,
        })
    }
}

impl fmt::Debug for CredentialSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialSnapshot")
            .field("name", &self.name)
            .field("keys", &self.values.len())
            .finish()
    }
}

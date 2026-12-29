//! `CredentialConfigProvider`: configuration keys stored as credentials.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::ErrorKind;
use std::sync::Arc;

use crate::credentials::{CredentialErrorCode, CredentialStoreError};
use crate::credentials::{CredentialProvider, SecretString};
use crate::error::ProviderError;
use crate::live::{LiveConfigProvider, LiveFuture, LiveWrite};
use crate::value::{ConfigValue, FromConfigValue, Text};

use crate::credentials::config_provider::keys::validate_segment;
use crate::credentials::config_provider::snapshot::CredentialSnapshot;
use crate::credentials::config_provider::stats::{Counters, ProviderStats};

/// The name used in `ProviderError::Unsupported`.
pub const PROVIDER_ID: &str = "credential-store";

/// Whether the storage key `<credential key>/<config key>` built from a
/// credential key and a config key of `key_len` bytes fits `max_key_bytes`,
/// the key limit the credential provider reports
/// (`CredentialProvider::max_key_bytes`, which for a
/// `NamespacedCredentialStore` is already less its `<namespace>.` prefix).
fn storage_key_fits(max_key_bytes: usize, credential_key: &str, key_len: usize) -> bool {
    credential_key
        .len()
        .saturating_add(1)
        .saturating_add(key_len)
        <= max_key_bytes
}

/// Serves an allowlist of configuration keys from a credential provider.
///
/// The config key `K` under the credential key `C` is the credential `C/K` in
/// the wrapped provider. To keep several services apart, wrap the provider in a
/// `NamespacedCredentialStore` before handing it over.
///
/// The type implements `LiveConfigProvider` only and has no inherent `get` or
/// `set`. `Debug` prints the name, the credential key and the allowlist size.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use pawells_config::credentials::CredentialConfigProvider;
/// use pawells_config::credentials::MemoryCredentialProvider;
///
/// let mut provider = CredentialConfigProvider::new(
///     "secrets",
///     Arc::new(MemoryCredentialProvider::new()),
///     "app",
/// )?;
/// provider.allow("API_TOKEN")?;
/// assert!(provider.is_allowed("API_TOKEN"));
/// assert!(!provider.is_allowed("OTHER"));
///
/// // A rejected key leaves the allowlist as it was.
/// assert!(provider.allow_keys(["GOOD", "a/b"]).is_err());
/// assert!(!provider.is_allowed("GOOD"));
///
/// assert!(CredentialConfigProvider::new(
///     "secrets",
///     Arc::new(MemoryCredentialProvider::new()),
///     "a/b",
/// ).is_err());
/// assert!(CredentialConfigProvider::new(
///     "  ",
///     Arc::new(MemoryCredentialProvider::new()),
///     "app",
/// ).is_err());
/// # Ok::<(), pawells_config::error::ProviderError>(())
/// ```
pub struct CredentialConfigProvider {
    name: String,
    credentials: Arc<dyn CredentialProvider>,
    credential_key: String,
    allowed: BTreeSet<String>,
    stats: Counters,
}

impl CredentialConfigProvider {
    /// Builds a provider with an empty allowlist.
    ///
    /// The name is what `ConfigProvider::name` and `LiveConfigProvider::name`
    /// report; it must not be empty or whitespace-only.
    ///
    /// # Errors
    ///
    /// [`ProviderError::InvalidProviderName`] when `name` is empty or
    /// whitespace-only, [`ProviderError::InvalidKey`] when `credential_key` breaks the
    /// [key-safety rule](crate::credentials::validate_segment) or leaves no room for a
    /// one-byte config key in the key limit of `credentials`
    /// (`CredentialProvider::max_key_bytes`: 1024 bytes for a plain store, so
    /// at most 1022 bytes, and less the `<namespace>.` prefix for a
    /// `NamespacedCredentialStore`), carrying the credential key.
    pub fn new(
        name: impl Into<String>,
        credentials: Arc<dyn CredentialProvider>,
        credential_key: impl Into<String>,
    ) -> Result<Self, ProviderError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(ProviderError::InvalidProviderName);
        }
        let credential_key = credential_key.into();
        validate_segment(&credential_key)?;
        if !storage_key_fits(credentials.max_key_bytes(), &credential_key, 1) {
            return Err(ProviderError::InvalidKey {
                key: credential_key,
            });
        }
        Ok(Self {
            name,
            credentials,
            credential_key,
            allowed: BTreeSet::new(),
            stats: Counters::new(),
        })
    }

    /// Returns a snapshot of the operation counters.
    ///
    /// Counts reads (hit, miss, error), writes and snapshot calls, and
    /// failures by closed kind ([`ERROR_KINDS`](crate::credentials::ERROR_KINDS)). It holds
    /// no key, credential key, provider name or value.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use pawells_config::credentials::CredentialConfigProvider;
    /// use pawells_config::credentials::MemoryCredentialProvider;
    ///
    /// let provider = CredentialConfigProvider::new(
    ///     "secrets",
    ///     Arc::new(MemoryCredentialProvider::new()),
    ///     "app",
    /// )?;
    /// assert_eq!(provider.stats().write_ok, 0);
    /// # Ok::<(), pawells_config::error::ProviderError>(())
    /// ```
    #[must_use]
    pub fn stats(&self) -> ProviderStats {
        self.stats.snapshot()
    }

    /// Adds one configuration key to the allowlist.
    ///
    /// Returns `&mut Self` so calls can be chained. A rejected key leaves the
    /// allowlist unchanged.
    ///
    /// # Errors
    ///
    /// [`ProviderError::InvalidKey`] carrying the key when it breaks the
    /// [key-safety rule](crate::credentials::validate_segment) or when the storage key
    /// `<credential key>/<key>` is longer than the key limit of the wrapped
    /// credential provider (`CredentialProvider::max_key_bytes`, which counts
    /// a `NamespacedCredentialStore` prefix).
    pub fn allow(&mut self, key: impl Into<String>) -> Result<&mut Self, ProviderError> {
        let key = key.into();
        self.check_key(&key)?;
        self.allowed.insert(key);
        Ok(self)
    }

    /// Adds several configuration keys to the allowlist.
    ///
    /// Every key is validated before any is added, so the allowlist is
    /// unchanged when any key is rejected.
    ///
    /// # Errors
    ///
    /// [`ProviderError::InvalidKey`] for the first key that [`allow`](Self::allow)
    /// would reject.
    pub fn allow_keys<I, S>(&mut self, keys: I) -> Result<&mut Self, ProviderError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let keys: Vec<String> = keys.into_iter().map(Into::into).collect();
        for key in &keys {
            self.check_key(key)?;
        }
        self.allowed.extend(keys);
        Ok(self)
    }

    /// Applies the key-safety rule and the storage-key length limit to a
    /// config key.
    fn check_key(&self, key: &str) -> Result<(), ProviderError> {
        validate_segment(key)?;
        if storage_key_fits(
            self.credentials.max_key_bytes(),
            &self.credential_key,
            key.len(),
        ) {
            Ok(())
        } else {
            Err(ProviderError::InvalidKey {
                key: key.to_owned(),
            })
        }
    }

    /// The credential key every configuration key is stored under.
    #[must_use]
    pub fn credential_key(&self) -> &str {
        &self.credential_key
    }

    /// Whether `key` is on the allowlist.
    #[must_use]
    pub fn is_allowed(&self, key: &str) -> bool {
        self.allowed.contains(key)
    }

    /// The credential name of a configuration key: `<credential key>/<key>`.
    fn storage_key(&self, key: &str) -> String {
        format!("{}/{key}", self.credential_key)
    }

    /// Reduces a credential-store error to a value-free provider error.
    ///
    /// `Cipher` is `Decryption`; a rejected key or namespace (`InvalidKey`,
    /// `NamespaceInvalid`, `KeyPrefixMismatch`, `ReservedKey`) is `InvalidKey`
    /// naming the storage key; any other failure is `Backend` whose
    /// `source_id` is the credential key and whose kind is derived from the
    /// code.
    fn map_error(&self, storage_key: &str, error: &CredentialStoreError) -> ProviderError {
        let kind = match error.code() {
            CredentialErrorCode::Cipher => return ProviderError::Decryption,
            CredentialErrorCode::InvalidKey
            | CredentialErrorCode::NamespaceInvalid
            | CredentialErrorCode::KeyPrefixMismatch
            | CredentialErrorCode::ReservedKey => {
                return ProviderError::InvalidKey {
                    key: storage_key.to_owned(),
                };
            }
            CredentialErrorCode::NotFound => ErrorKind::NotFound,
            CredentialErrorCode::SetContention => ErrorKind::WouldBlock,
            _ => ErrorKind::Other,
        };
        ProviderError::Backend {
            source_id: self.credential_key.clone(),
            kind,
        }
    }

    async fn read(&self, key: &str) -> Result<Option<ConfigValue>, ProviderError> {
        let result = self.read_value(key).await;
        self.stats.record_read(&result);
        result
    }

    async fn read_value(&self, key: &str) -> Result<Option<ConfigValue>, ProviderError> {
        if !self.is_allowed(key) {
            return Ok(None);
        }
        let storage_key = self.storage_key(key);
        // The one place a secret is copied out: the `ConfigValue` owns plain
        // text that is not zeroized (`pawells-config` has no secret-typed value).
        match self.credentials.get(&storage_key).await {
            Ok(secret) => Ok(Some(ConfigValue::String(secret.expose_secret().to_owned()))),
            Err(error) if error.code() == CredentialErrorCode::NotFound => Ok(None),
            Err(error) => Err(self.map_error(&storage_key, &error)),
        }
    }

    async fn write(&self, write: LiveWrite<'_>) -> Result<(), ProviderError> {
        let result = self.write_value(write).await;
        self.stats.record_write(&result);
        result
    }

    async fn write_value(&self, write: LiveWrite<'_>) -> Result<(), ProviderError> {
        if !self.is_allowed(write.key) {
            return Err(ProviderError::Unsupported {
                provider: PROVIDER_ID,
            });
        }
        let text = Text::from_config_value(write.value)
            .map_err(|_| ProviderError::Serialization)?
            .0;
        let storage_key = self.storage_key(write.key);
        self.credentials
            .set(&storage_key, &SecretString::new(text))
            .await
            .map_err(|error| self.map_error(&storage_key, &error))
    }

    /// Loads every allowlisted key once and returns a point-in-time snapshot.
    ///
    /// A key with no credential is absent from the snapshot. Any failure other
    /// than a missing credential fails the whole call, so a half-loaded
    /// configuration is never returned.
    ///
    /// # Cost
    ///
    /// The call makes one `CredentialProvider::get` per allowlisted key, in
    /// ascending key order and one after another (the trait has no batched
    /// read), so its time grows with the allowlist size times the store
    /// latency. It is meant for small allowlists and for a single call at
    /// registration, not for a hot path; a caller that needs one value uses
    /// the live `LiveConfigProvider::get`.
    ///
    /// # Errors
    ///
    /// [`ProviderError::Decryption`] for a cipher failure,
    /// [`ProviderError::InvalidKey`] for a key or namespace the credential store
    /// rejects and [`ProviderError::Backend`] for any other credential-store
    /// failure.
    pub async fn snapshot(&self) -> Result<CredentialSnapshot, ProviderError> {
        let result = self.load_snapshot().await;
        self.stats.record_snapshot(&result);
        result
    }

    async fn load_snapshot(&self) -> Result<CredentialSnapshot, ProviderError> {
        let mut values = BTreeMap::new();
        for key in &self.allowed {
            if let Some(value) = self.read(key).await? {
                values.insert(key.clone(), value);
            }
        }
        Ok(CredentialSnapshot::new(self.name.clone(), values))
    }
}

impl LiveConfigProvider for CredentialConfigProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn get<'a>(&'a self, key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
        Box::pin(self.read(key))
    }

    fn set<'a>(&'a self, write: LiveWrite<'a>) -> LiveFuture<'a, ()> {
        Box::pin(self.write(write))
    }
}

impl fmt::Debug for CredentialConfigProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialConfigProvider")
            .field("name", &self.name)
            .field("credential_key", &self.credential_key)
            .field("allowed_keys", &self.allowed.len())
            .finish()
    }
}

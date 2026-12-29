//! The credential-backed configuration provider.
//!
//! Some configuration values are secrets (a database password, an API token) and
//! belong in a credential store, not in a configuration file.
//! [`CredentialConfigProvider`] serves an explicit allowlist of configuration
//! keys from any [`CredentialProvider`](crate::credentials::CredentialProvider):
//! the config key `DB_PASSWORD` under the credential key `app` is the
//! credential `app/DB_PASSWORD`.
//!
//! # Two ways in
//!
//! [`CredentialConfigProvider`] implements `LiveConfigProvider` (one key per
//! read and write, through `ConfigManager::enable_live_reads`). Its
//! [`snapshot`](CredentialConfigProvider::snapshot) method loads every
//! allowlisted key once and returns a [`CredentialSnapshot`], a plain-data
//! synchronous `ConfigProvider` for `ConfigManager::register_provider`.
//!
//! ```
//! use std::sync::Arc;
//!
//! # fn block_on<F: Future>(f: F) -> F::Output { let mut f = std::pin::pin!(f); let mut cx = std::task::Context::from_waker(std::task::Waker::noop()); loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } } }
//! use pawells_config::key::ConfigKey;
//! use pawells_config::live::{LiveConfigProvider, LiveWrite};
//! use pawells_config::manager::ConfigManager;
//! use pawells_config::value::ConfigValue;
//! use pawells_config::credentials::CredentialConfigProvider;
//! use pawells_config::credentials::MemoryCredentialProvider;
//!
//! let credentials = Arc::new(MemoryCredentialProvider::new());
//! let mut provider = CredentialConfigProvider::new("secrets", credentials, "app")?;
//! provider.allow("DB_PASSWORD")?;
//! let provider = Arc::new(provider);
//!
//! // Write through the live path, then boot a manager from a snapshot.
//! let value = ConfigValue::String("hunter2".to_owned());
//! block_on(provider.set(LiveWrite::new("DB_PASSWORD", &value, true)))?;
//!
//! let password = ConfigKey::<String>::builder("DB_PASSWORD").secret().build()?;
//! let manager = ConfigManager::new();
//! manager.register(&password)?;
//! manager.register_provider(&block_on(provider.snapshot())?)?;
//! assert_eq!(manager.get(&password)?, "hunter2");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Keys
//!
//! The provider owns its key-safety rule, because the credential store
//! deliberately does not enforce one. The credential key and every allowlisted
//! config key must be non-empty, not whitespace-only, free of `/`, `\` and
//! control characters, and not exactly `..`, and the storage key
//! `<credential key>/<config key>` must fit the key limit of the given
//! credential provider (1024 bytes, less the `<namespace>.` prefix of a
//! `NamespacedCredentialStore`); anything else is rejected with
//! `ProviderError::InvalidKey` when it is configured, never at read time. The
//! provider name must not be empty or whitespace-only
//! (`ProviderError::InvalidProviderName`).
//!
//! # Values
//!
//! A credential is text. A read returns `ConfigValue::String`; the typed
//! conversions of the manager already read numbers and booleans from text. A
//! write accepts a string, an integer, a float or a boolean and stores its text
//! form; a list or `Null` is `ProviderError::Serialization`. A secret is
//! exposed only where the text becomes a `ConfigValue`, and no error or
//! `Debug` output carries a value. That text, the snapshot's copy and every
//! copy `load` returns are plain strings that are not zeroized.
//!
//! # Failures
//!
//! A missing credential is `Ok(None)`. A key outside the allowlist reads as
//! absent without touching the store, and a write to one is
//! `ProviderError::Unsupported`. A cipher failure of the credential store (a
//! wrong key, for example) is `ProviderError::Decryption`; a key or namespace
//! the store rejects is `ProviderError::InvalidKey` naming the storage key;
//! every other credential-store failure surfaces as `ProviderError::Backend`
//! whose `source_id` is the credential key. The futures are not `Send`.
//! See `docs/config-provider/SPEC.md` for the full contract.
//!
//! # Statistics
//!
//! [`CredentialConfigProvider::stats`] returns a [`ProviderStats`]: reads,
//! writes and snapshot calls by closed outcome and failures by one of
//! [`ERROR_KINDS`]. It never holds a key, credential key, provider name or
//! value.

mod keys;
mod provider;
mod snapshot;
mod stats;

pub use keys::validate_segment;
pub use provider::{CredentialConfigProvider, PROVIDER_ID};
pub use snapshot::CredentialSnapshot;
pub use stats::{ERROR_KINDS, ProviderStats};

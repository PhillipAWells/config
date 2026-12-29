//! Typed, layered configuration with pluggable providers.
//!
//! `pawells-config` gives an application typed key descriptors ([`ConfigKey`](key::ConfigKey)) over a closed wire
//! enum ([`ConfigValue`](value::ConfigValue)), a [`ConfigManager`](manager::ConfigManager) that resolves values across tiers, and a
//! synchronous [`ConfigProvider`](provider::ConfigProvider) trait that backends implement. This crate ships an in-memory
//! provider ([`MemoryProvider`](memory::MemoryProvider)) always, plus an environment and `.env` provider and a JSON file
//! provider behind features. Other crates implement [`ConfigProvider`](provider::ConfigProvider) for their own hosts.
//!
//! # Features
//!
//! No feature is enabled by default. Features are additive and each builds alone.
//!
//! | Feature  | Enables                                                                |
//! |----------|------------------------------------------------------------------------|
//! | (always) | values, keys, sections, errors, `ConfigManager`, `MemoryProvider`      |
//! | `env`    | the `env` module: `EnvProvider` and `.env` parsing and writing         |
//! | `json`   | the `json` module: `JsonProvider`                                      |
//! | `global` | the `global` module: a process-wide default manager                    |
//! | `credentials` | the `credentials` module: a credential store and a provider on it |
//! | `testing` | the `credentials::testing` contract suite (implies `credentials`)  |
//!
//! A browser `localStorage` provider is not part of this crate. The crate that owns
//! the host implements the public [`ConfigProvider`](provider::ConfigProvider) trait.
//!
//! # Layering
//!
//! A value resolves at read time through three tiers: `DEFAULT` < provider < `OVERRIDE`.
//!
//! - `DEFAULT` is the default registered with the key.
//! - The provider tier holds values loaded by [`ConfigManager::register_provider`](manager::ConfigManager::register_provider). Any number
//!   of providers may be registered; they layer in call order per key, so the last registered
//!   provider that supplies a key wins. A provider that does not supply a key leaves an earlier
//!   provider's value in effect.
//! - `OVERRIDE` is set explicitly with [`ConfigManager::set`](manager::ConfigManager::set) and beats every provider.
//!
//! # Examples
//!
//! ```
//! use pawells_config::key::ConfigKey;
//! use pawells_config::manager::ConfigManager;
//! use pawells_config::memory::MemoryProvider;
//! use pawells_config::value::ConfigValue;
//!
//! # fn main() -> Result<(), pawells_config::error::ConfigError> {
//! let manager = ConfigManager::new();
//!
//! let port: ConfigKey<i64> = ConfigKey::builder("APP_PORT")
//!     .default_value(8080)
//!     .description("TCP port the service listens on")
//!     .build()?;
//! manager.register(&port)?;
//! assert_eq!(manager.get(&port)?, 8080);
//!
//! let provider = MemoryProvider::new("memory").with("APP_PORT", ConfigValue::Int(9090));
//! manager.register_provider(&provider)?;
//! assert_eq!(manager.get(&port)?, 9090);
//!
//! manager.set(&port, 7070)?;
//! assert_eq!(manager.get(&port)?, 7070);
//! # Ok(())
//! # }
//! ```
//!
//! # Statistics
//!
//! [`ConfigManager::stats`](manager::ConfigManager::stats) returns a std-only
//! [`ConfigStats`](stats::ConfigStats) snapshot of operation counts by closed
//! outcome and failures by [`ConfigError::kind`](error::ConfigError::kind). The
//! counters never hold a key, provider or value.
//!
//! # Strict validation
//!
//! A provider value that fails a key's conversion or validator fails the call.
//! [`ConfigManager::set_strict`](manager::ConfigManager::set_strict) with `false`
//! skips such values and reports them to the warning handler instead.
//!
//! # Secrets
//!
//! A key built with `ConfigKeyBuilder::secret` is flagged secret. Secret-flagged values are
//! masked by `ConfigManager::redact`, dropped from validation errors and hidden in `Debug`
//! output. `SaveMode::Template` blanks them when saving; `SaveMode::Snapshot` writes them in
//! clear text, so a provider that writes a snapshot must protect the destination. On unix the
//! file providers create files with mode 0o600; the mode is not applied on Windows, where a
//! written file inherits the ACLs of its directory, so keep the directory private there. Error
//! messages never carry configuration values: they carry key names, provider names and paths
//! only.
//!
//! Providers that type values on load (`EnvProvider` without `raw_strings`) can change the text
//! of a secret that looks quoted, numeric or boolean; load such providers with `raw_strings` and
//! read secret keys as `String`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)
)]
#![cfg_attr(
    not(test),
    deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)
)]

pub mod error;
pub mod key;
pub mod live;
pub mod manager;
pub mod memory;
pub mod provider;
pub mod stats;
pub mod value;

#[cfg(feature = "credentials")]
pub mod credentials;
#[cfg(feature = "env")]
pub mod env;
#[cfg(any(feature = "env", feature = "json"))]
mod fsio;
#[cfg(feature = "global")]
pub mod global;
#[cfg(feature = "json")]
pub mod json;
#[cfg(any(feature = "env", feature = "json"))]
mod literal;
#[cfg(test)]
mod test_support;

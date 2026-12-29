//! Credential storage (feature `credentials`).
//!
//! The module holds the [`CredentialProvider`] contract (`get`, `set`,
//! `delete`, `list`, `exists` over string keys and secret values), the
//! redacting [`SecretString`] value type, the [`CredentialStore`] registry
//! facade (one provider per namespace), the [`NamespacedCredentialStore`]
//! key-prefix isolation wrapper, an in-memory provider
//! ([`MemoryCredentialProvider`]), a coded, value-free
//! [`CredentialStoreError`] and [`CredentialConfigProvider`], which serves
//! configuration keys out of any credential provider. There is no production
//! backend and no I/O. See `docs/credentials/SPEC.md` and
//! `docs/config-provider/SPEC.md` for the full contracts.
//!
//! # Async model
//!
//! There is no executor. [`CredentialProvider`] is dyn-compatible and returns
//! boxed, non-`Send` futures ([`CredentialFuture`]); provider objects are
//! `Send + Sync`, so an `Arc<dyn CredentialProvider>` can be shared across
//! threads. Because the futures are not `Send`, a tokio multi-thread caller
//! drives them on a current-thread runtime, inside a `LocalSet`, or with
//! `block_on` on a dedicated thread.
//!
//! # Keys and namespaces
//!
//! A key is valid when it is non-empty, at most [`MAX_KEY_BYTES`] bytes and
//! contains no NUL ([`validate_key`]). No other character is restricted. A
//! namespace used with [`NamespacedCredentialStore`] is valid when it is
//! non-empty, at most [`MAX_NAMESPACE_BYTES`] bytes and contains no
//! [`NAMESPACE_SEPARATOR`] ([`validate_namespace`]); [`DEFAULT_NAMESPACE`]
//! (the empty string) is only a registry label in [`CredentialStore`]. Invalid
//! input never echoes the offending text.
//!
//! # Statistics
//!
//! [`CredentialStore::stats`] returns a [`CredentialStats`]: operation counts
//! by closed outcome and failures by [`CredentialErrorCode`]. It never holds a
//! key, namespace or value.
//!
//! # Secrets
//!
//! Values are [`SecretString`]s. Its `Debug` output is always
//! `SecretString(<redacted>)` (no content, no length), the only ways out are
//! `expose_secret` and `into_exposed`, and the buffer is wiped on drop.
//!
//! # Examples
//!
//! ```
//! # fn block_on<F: Future>(f: F) -> F::Output { let mut f = std::pin::pin!(f); let mut cx = std::task::Context::from_waker(std::task::Waker::noop()); loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } } }
//! use pawells_config::credentials::{
//!     CredentialProvider, ListOptions, MemoryCredentialProvider, SecretString,
//! };
//!
//! let provider = MemoryCredentialProvider::new();
//! block_on(provider.set("api-token", &SecretString::new("s3cret"))).unwrap();
//!
//! let value = block_on(provider.get("api-token")).unwrap();
//! assert_eq!(value.expose_secret(), "s3cret");
//! assert_eq!(format!("{value:?}"), "SecretString(<redacted>)");
//!
//! let keys = block_on(provider.list(&ListOptions::new().with_prefix("api-"))).unwrap();
//! assert_eq!(keys, ["api-token"]);
//! ```

mod config_provider;
mod error;
mod key;
mod memory;
mod namespaced;
mod provider;
mod secret;
mod stats;
mod store;
#[cfg(feature = "testing")]
pub mod testing;

// The modules are private: these items have this module as their only public path.
pub use config_provider::{
    CredentialConfigProvider, CredentialSnapshot, ERROR_KINDS, PROVIDER_ID, ProviderStats,
    validate_segment,
};
pub use error::{CipherError, CredentialErrorCode, CredentialStoreError};
pub use key::{
    DEFAULT_NAMESPACE, MAX_KEY_BYTES, MAX_NAMESPACE_BYTES, NAMESPACE_SEPARATOR, validate_key,
    validate_namespace,
};
pub use memory::MemoryCredentialProvider;
pub use namespaced::NamespacedCredentialStore;
pub use provider::{
    CredentialFuture, CredentialProvider, ListOptions, conditional_set_conflict,
    conditional_set_not_supported, is_conditional_set_conflict, is_conditional_set_not_supported,
};
pub use secret::SecretString;
pub use stats::{CredentialStats, OutcomeCounts};
pub use store::CredentialStore;

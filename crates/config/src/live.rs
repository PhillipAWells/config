//! The live-read configuration provider abstraction.
//!
//! A [`LiveConfigProvider`] reads and writes one configuration value at a time
//! from an asynchronous backend. The trait is dyn-compatible: its futures are
//! boxed ([`LiveFuture`]). The futures are **not** `Send`, so the public surface
//! is identical on native targets and on `wasm32`. The provider object itself is
//! `Send + Sync`.
//!
//! The crate has no executor; the futures depend on `core::future::Future` and
//! `core::pin::Pin` only.
//!
//! # Example
//!
//! ```
//! use std::future::{Future, ready};
//! use std::pin::pin;
//! use std::sync::Arc;
//! use std::task::{Context, Poll, Waker};
//!
//! use pawells_config::error::ProviderError;
//! use pawells_config::live::{LiveConfigProvider, LiveFuture};
//! use pawells_config::value::ConfigValue;
//!
//! struct Fixed;
//!
//! impl LiveConfigProvider for Fixed {
//!     fn name(&self) -> &str {
//!         "fixed"
//!     }
//!
//!     fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
//!         Box::pin(ready(Ok(Some(ConfigValue::Int(8080)))))
//!     }
//! }
//!
//! let provider: Arc<dyn LiveConfigProvider> = Arc::new(Fixed);
//! let mut future = pin!(provider.get("APP_PORT"));
//! let mut cx = Context::from_waker(Waker::noop());
//! let Poll::Ready(result) = future.as_mut().poll(&mut cx) else {
//!     panic!("the future is already complete");
//! };
//! assert_eq!(result, Ok(Some(ConfigValue::Int(8080))));
//! # Ok::<(), ProviderError>(())
//! ```

use std::fmt;
use std::future::{Future, ready};
use std::pin::Pin;

use crate::error::ProviderError;
use crate::value::ConfigValue;

/// A boxed, non-`Send` future returned by a [`LiveConfigProvider`].
///
/// # Example
///
/// ```
/// use std::future::ready;
///
/// use pawells_config::live::LiveFuture;
///
/// let future: LiveFuture<'static, u8> = Box::pin(ready(Ok(1)));
/// drop(future);
/// ```
pub type LiveFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ProviderError>> + 'a>>;

/// An asynchronous source and sink of single configuration values.
///
/// The trait is dyn-compatible (`Arc<dyn LiveConfigProvider>` works) and requires
/// `Send + Sync` of the provider object. The returned futures are not `Send`.
/// A provider must return value-free errors: key names, provider names and type
/// names only.
///
/// # Example
///
/// ```
/// use std::future::ready;
///
/// use pawells_config::live::{LiveConfigProvider, LiveFuture};
/// use pawells_config::value::ConfigValue;
///
/// struct Empty;
///
/// impl LiveConfigProvider for Empty {
///     fn name(&self) -> &str {
///         "empty"
///     }
///
///     fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
///         Box::pin(ready(Ok(None)))
///     }
/// }
///
/// assert_eq!(Empty.name(), "empty");
/// ```
pub trait LiveConfigProvider: Send + Sync {
    /// A short, stable name for this provider, used in diagnostics.
    fn name(&self) -> &str;

    /// Reads the current stored value of `key`; `Ok(None)` means "no record".
    ///
    /// # Errors
    ///
    /// The future resolves to a [`ProviderError`] when the backend cannot be
    /// read or its content cannot be interpreted.
    fn get<'a>(&'a self, key: &'a str) -> LiveFuture<'a, Option<ConfigValue>>;

    /// Writes one value.
    ///
    /// The default body returns a ready future of
    /// `Err(ProviderError::Unsupported { provider: "live" })`. The name is the
    /// literal `"live"`, not [`name`](Self::name), because the error field only
    /// holds a `&'static str`. A provider that wants its own name in that error
    /// overrides this method.
    ///
    /// # Errors
    ///
    /// The future resolves to a [`ProviderError`] when the backend cannot be
    /// written or the provider does not support writing.
    fn set<'a>(&'a self, write: LiveWrite<'a>) -> LiveFuture<'a, ()> {
        let _ = write;
        Box::pin(ready(Err(ProviderError::Unsupported { provider: "live" })))
    }
}

/// One value handed to [`LiveConfigProvider::set`].
///
/// A provider for untrusted media can refuse to persist the value when
/// [`LiveWrite::is_secret`] is `true`. The [`fmt::Debug`] output never shows the
/// value of a secret write.
///
/// # Example
///
/// ```
/// use pawells_config::live::LiveWrite;
/// use pawells_config::value::ConfigValue;
///
/// let value = ConfigValue::String("hunter2".to_owned());
/// let write = LiveWrite::new("DB_PASSWORD", &value, true);
/// assert!(!format!("{write:?}").contains("hunter2"));
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct LiveWrite<'a> {
    /// Full key name.
    pub key: &'a str,
    /// The value to write.
    pub value: &'a ConfigValue,
    /// Whether the value is secret and must not reach untrusted media.
    pub is_secret: bool,
}

impl<'a> LiveWrite<'a> {
    /// Builds a live write.
    #[must_use]
    pub fn new(key: &'a str, value: &'a ConfigValue, is_secret: bool) -> Self {
        Self {
            key,
            value,
            is_secret,
        }
    }
}

impl fmt::Debug for LiveWrite<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("LiveWrite");
        debug.field("key", &self.key);
        if self.is_secret {
            debug.field("value", &format_args!("<redacted>"));
        } else {
            debug.field("value", &self.value);
        }
        debug.field("is_secret", &self.is_secret).finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::test_support::block_on;

    use super::*;

    const SENTINEL: &str = "s3cr3t-sentinel-value";

    fn assert_send_sync<T: Send + Sync + ?Sized>() {}

    fn assert_copy_clone<T: Copy + Clone>() {}

    struct GetOnly;

    impl LiveConfigProvider for GetOnly {
        fn name(&self) -> &str {
            "get-only"
        }

        fn get<'a>(&'a self, key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
            let found = (key == "A").then_some(ConfigValue::Bool(true));
            Box::pin(ready(Ok(found)))
        }
    }

    #[test]
    fn dyn_provider_is_usable() {
        let provider: Arc<dyn LiveConfigProvider> = Arc::new(GetOnly);
        assert_eq!(provider.name(), "get-only");
        assert_eq!(
            block_on(provider.get("A")),
            Ok(Some(ConfigValue::Bool(true)))
        );
        assert_eq!(block_on(provider.get("B")), Ok(None));
    }

    #[test]
    fn default_set_is_unsupported() {
        let provider = GetOnly;
        let value = ConfigValue::Int(1);
        let result = block_on(provider.set(LiveWrite::new("A", &value, false)));
        assert_eq!(result, Err(ProviderError::Unsupported { provider: "live" }));
    }

    #[test]
    fn secret_write_debug_is_redacted() {
        let value = ConfigValue::String(SENTINEL.to_owned());
        let write = LiveWrite::new("API_TOKEN", &value, true);
        let text = format!("{write:?}");
        assert!(!text.contains(SENTINEL));
        assert!(text.contains("<redacted>"));
        assert!(text.contains("API_TOKEN"));
        assert!(!format!("{write:#?}").contains(SENTINEL));
    }

    #[test]
    fn non_secret_write_debug_shows_value() {
        let value = ConfigValue::String("visible-value".to_owned());
        let write = LiveWrite::new("APP_NAME", &value, false);
        let text = format!("{write:?}");
        assert!(text.contains("visible-value"));
        assert!(!text.contains("<redacted>"));
    }

    #[test]
    fn trait_object_and_write_are_send_sync_copy() {
        assert_send_sync::<dyn LiveConfigProvider>();
        assert_send_sync::<Arc<dyn LiveConfigProvider>>();
        assert_send_sync::<LiveWrite<'static>>();
        assert_copy_clone::<LiveWrite<'static>>();
        let value = ConfigValue::Bool(false);
        let write = LiveWrite::new("K", &value, false);
        let copy = write;
        assert_eq!(write.key, copy.key);
        assert!(std::ptr::eq(write.value, copy.value));
    }
}

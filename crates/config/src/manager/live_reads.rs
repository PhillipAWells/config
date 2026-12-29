//! The per-key live-read methods of the manager.
//!
//! No lock is held across an await: each method clones what it needs out of
//! the lock, drops the guard, then awaits.

use std::sync::Arc;

use super::{ConfigManager, Tier, check_value, convert, validation};
use crate::error::ConfigError;
use crate::key::{AsKeyName, ConfigKey, KeyEntry, KeyId};
use crate::live::{LiveConfigProvider, LiveWrite};
use crate::stats::Op;
use crate::value::{ConfigValue, FromConfigValue, IntoConfigValue};

impl ConfigManager {
    /// Opts a registered key in to live reads through `provider`.
    ///
    /// From now on [`ConfigManager::get_async`], [`ConfigManager::get_value_async`]
    /// and [`ConfigManager::set_async`] reach the provider for this key. Opt-in
    /// is per key and never implicit. The provider is not called here. Enabling
    /// an already enabled key replaces its provider; the previous `Arc` is
    /// dropped after the lock is released. The synchronous reads never see a
    /// live value.
    ///
    /// # Errors
    ///
    /// [`ConfigError::NotRegistered`], or [`ConfigError::Registration`] when
    /// the name is registered under another [`KeyId`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::future::ready;
    /// use std::sync::Arc;
    ///
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::live::{LiveConfigProvider, LiveFuture};
    /// use pawells_config::manager::ConfigManager;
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
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// assert!(manager.enable_live_reads(&port, Arc::new(Empty)).is_err());
    /// manager.register(&port)?;
    /// manager.enable_live_reads(&port, Arc::new(Empty))?;
    /// assert!(manager.is_live_read_enabled("PORT"));
    /// manager.disable_live_reads("PORT");
    /// assert!(!manager.is_live_read_enabled("PORT"));
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn enable_live_reads<T>(
        &self,
        key: &ConfigKey<T>,
        provider: Arc<dyn LiveConfigProvider>,
    ) -> Result<(), ConfigError> {
        let entry = key.entry();
        let previous = {
            let mut state = self.write();
            state.slot_for(&entry.name, entry.id)?;
            state.live.insert(entry.name.clone(), provider)
        };
        drop(previous);
        Ok(())
    }

    /// Removes the live-read opt-in of a key, given as a `&ConfigKey` or a
    /// name; a no-op when there is none.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let manager = ConfigManager::new();
    /// manager.disable_live_reads("ABSENT");
    /// assert!(!manager.is_live_read_enabled("ABSENT"));
    /// ```
    pub fn disable_live_reads(&self, key: impl AsKeyName) {
        let previous = self.write().live.remove(key.key_name());
        drop(previous);
    }

    /// Reports whether a key, given as a `&ConfigKey` or a name, is opted in
    /// to live reads.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::manager::ConfigManager;
    ///
    /// assert!(!ConfigManager::new().is_live_read_enabled("PORT"));
    /// ```
    #[must_use]
    pub fn is_live_read_enabled(&self, key: impl AsKeyName) -> bool {
        self.read().live.contains_key(key.key_name())
    }

    /// Reads a key, from its live provider when it is opted in.
    ///
    /// A key without live reads resolves exactly as [`ConfigManager::get`]. For
    /// a live key the provider is read on every call and the result is never
    /// cached; the provider tier and the OVERRIDE tier are not consulted. The
    /// value is validated and converted exactly as `get` does, with the same
    /// redaction. `Ok(None)` from the provider ("no record") falls back to the
    /// DEFAULT tier value. The manager never serves a stale value and no lock
    /// is held while the provider future runs.
    ///
    /// # Errors
    ///
    /// As [`ConfigManager::get`]; [`ConfigError::NotSet`] when the provider has
    /// no record and the key has no default; [`ConfigError::Provider`] when the
    /// provider fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::future::{Future, ready};
    /// use std::pin::pin;
    /// use std::sync::Arc;
    /// use std::task::{Context, Poll, Waker};
    ///
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::live::{LiveConfigProvider, LiveFuture};
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::value::ConfigValue;
    ///
    /// struct Fixed;
    ///
    /// impl LiveConfigProvider for Fixed {
    ///     fn name(&self) -> &str {
    ///         "fixed"
    ///     }
    ///
    ///     fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
    ///         Box::pin(ready(Ok(Some(ConfigValue::Int(9000)))))
    ///     }
    /// }
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// manager.enable_live_reads(&port, Arc::new(Fixed))?;
    /// let mut future = pin!(manager.get_async(&port));
    /// let mut cx = Context::from_waker(Waker::noop());
    /// let Poll::Ready(value) = future.as_mut().poll(&mut cx) else {
    ///     panic!("the provider future is already complete");
    /// };
    /// assert_eq!(value?, 9000);
    /// assert_eq!(manager.get(&port)?, 80);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub async fn get_async<T: FromConfigValue>(
        &self,
        key: &ConfigKey<T>,
    ) -> Result<T, ConfigError> {
        let wanted = key.entry();
        let result = match self.resolve_async(&wanted.name, Some(wanted.id)).await {
            Ok((_, value)) => convert(key, &value),
            Err(err) => Err(err),
        };
        self.counters.record(Op::Read, &result);
        result
    }

    /// Reads a registered key by name, untyped, from its live provider when it
    /// is opted in.
    ///
    /// The untyped form of [`ConfigManager::get_async`]; the raw value is
    /// returned, including for secret keys.
    ///
    /// # Errors
    ///
    /// [`ConfigError::NotRegistered`], [`ConfigError::NotSet`],
    /// [`ConfigError::Validation`] or [`ConfigError::Provider`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::future::Future;
    /// use std::pin::pin;
    /// use std::task::{Context, Poll, Waker};
    ///
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// let mut future = pin!(manager.get_value_async("PORT"));
    /// let mut cx = Context::from_waker(Waker::noop());
    /// let Poll::Ready(value) = future.as_mut().poll(&mut cx) else {
    ///     panic!("no provider is involved");
    /// };
    /// assert_eq!(value?, ConfigValue::Int(80));
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub async fn get_value_async(&self, name: &str) -> Result<ConfigValue, ConfigError> {
        let result = match self.resolve_async(name, None).await {
            Ok((entry, value)) => check_value(&entry, &value)
                .map_err(|kind| validation(&entry, kind))
                .map(|()| value),
            Err(err) => Err(err),
        };
        self.counters.record(Op::Read, &result);
        result
    }

    /// Sets the override value, then writes it through to the live provider.
    ///
    /// The value is validated and applied to the OVERRIDE tier exactly as
    /// [`ConfigManager::set`] (so `get` reflects it at once). Only if that
    /// succeeds, and the key is opted in to live reads, is the provider's
    /// `set` awaited with a [`LiveWrite`]. A key without live reads behaves as
    /// `set` and no provider is called. If the provider fails, the OVERRIDE
    /// stays applied. A provider that does not override `set` fails with
    /// `ProviderError::Unsupported`. Dropping the future after its first poll
    /// can leave the OVERRIDE applied without the provider write.
    ///
    /// # Errors
    ///
    /// As [`ConfigManager::set`]; [`ConfigError::Provider`] when the provider
    /// fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::future::{Future, ready};
    /// use std::pin::pin;
    /// use std::sync::Arc;
    /// use std::task::{Context, Poll, Waker};
    ///
    /// use pawells_config::error::{ConfigError, ProviderError};
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::live::{LiveConfigProvider, LiveFuture};
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::value::ConfigValue;
    ///
    /// struct ReadOnly;
    ///
    /// impl LiveConfigProvider for ReadOnly {
    ///     fn name(&self) -> &str {
    ///         "read-only"
    ///     }
    ///
    ///     fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
    ///         Box::pin(ready(Ok(None)))
    ///     }
    /// }
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// manager.enable_live_reads(&port, Arc::new(ReadOnly))?;
    /// let mut future = pin!(manager.set_async(&port, 9000));
    /// let mut cx = Context::from_waker(Waker::noop());
    /// let Poll::Ready(result) = future.as_mut().poll(&mut cx) else {
    ///     panic!("the provider future is already complete");
    /// };
    /// assert_eq!(
    ///     result,
    ///     Err(ConfigError::Provider(ProviderError::Unsupported { provider: "live" }))
    /// );
    /// // The override stays applied.
    /// assert_eq!(manager.get(&port)?, 9000);
    /// # Ok::<(), ConfigError>(())
    /// ```
    pub async fn set_async<T: IntoConfigValue>(
        &self,
        key: &ConfigKey<T>,
        value: T,
    ) -> Result<(), ConfigError> {
        let result = self.write_through(key, value).await;
        self.counters.record(Op::Write, &result);
        result
    }

    async fn write_through<T: IntoConfigValue>(
        &self,
        key: &ConfigKey<T>,
        value: T,
    ) -> Result<(), ConfigError> {
        let entry = key.entry();
        self.read().slot_for(&entry.name, entry.id)?;
        // The live provider is read in the commit's write-lock section.
        let live = self.commit(entry, value.into_config_value(), Tier::Override, true)?;
        if let Some((provider, encoded)) = live {
            provider
                .set(LiveWrite::new(&entry.name, &encoded, entry.secret))
                .await?;
        }
        Ok(())
    }

    /// Resolves a read for the async methods. The provider `Arc` is cloned out
    /// of the lock and no guard is alive across an await; a key without live
    /// reads is resolved in the same read-lock section.
    async fn resolve_async(
        &self,
        name: &str,
        id: Option<KeyId>,
    ) -> Result<(Arc<KeyEntry>, ConfigValue), ConfigError> {
        let live = {
            let state = self.read();
            match state.live.get(name) {
                None => {
                    let (slot, value) = state.lookup(name, id, None)?;
                    return Ok((Arc::clone(&slot.entry), value.clone()));
                }
                Some(provider) => {
                    let slot = state
                        .keys
                        .get(name)
                        .ok_or_else(|| ConfigError::NotRegistered {
                            key: name.to_owned(),
                        })?;
                    if id.is_some_and(|id| id != slot.entry.id) {
                        return Err(ConfigError::Registration {
                            key: name.to_owned(),
                        });
                    }
                    (Arc::clone(provider), Arc::clone(&slot.entry))
                }
            }
        };
        let (provider, entry) = live;
        match provider.get(name).await? {
            Some(value) => Ok((entry, value)),
            None => self.fetch(name, id, Some(Tier::Default)),
        }
    }
}

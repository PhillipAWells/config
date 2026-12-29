//! Saving through a provider and the redacted display paths of the manager.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{ConfigManager, Slot, check_value, validation};
use crate::error::ConfigError;
use crate::key::KeyEntry;
use crate::provider::{ConfigProvider, SaveEntry, SaveMode};
use crate::value::ConfigValue;

/// A key's redacted value (`Err`, final) or its entry and value still to be
/// validated outside the lock (`Ok`).
type RedactRow = Result<(Arc<KeyEntry>, ConfigValue), ConfigValue>;

impl ConfigManager {
    /// Writes one [`SaveEntry`] per registered key, in registration order.
    ///
    /// `SaveMode::Template` carries the registered defaults, except that a secret
    /// key always has `value: None` (its default never reaches the provider);
    /// `SaveMode::Snapshot` carries the resolved values. A key with no value
    /// has `value: None`.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Validation`] if a snapshot value fails validation (nothing
    /// is written); [`ConfigError::Provider`] if the provider fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pawells_config::error::ProviderError;
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::provider::{ConfigProvider, SaveEntry, SaveMode};
    /// use pawells_config::value::ConfigValue;
    ///
    /// struct Sink;
    ///
    /// impl ConfigProvider for Sink {
    ///     fn name(&self) -> &str {
    ///         "sink"
    ///     }
    ///
    ///     fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
    ///         Ok(BTreeMap::new())
    ///     }
    ///
    ///     fn save(&self, entries: &[SaveEntry], _: SaveMode) -> Result<(), ProviderError> {
    ///         assert_eq!(entries.len(), 1);
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// manager.save(&Sink, SaveMode::Template)?;
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn save(&self, provider: &dyn ConfigProvider, mode: SaveMode) -> Result<(), ConfigError> {
        let rows: Vec<(Arc<KeyEntry>, String, String, Option<ConfigValue>)> = {
            let state = self.read();
            state
                .order
                .iter()
                .filter_map(|name| state.keys.get(name))
                .map(|slot| {
                    let name = &slot.entry.name;
                    // A template never carries a secret value, so no provider
                    // can persist one by mistake.
                    let value = match mode {
                        SaveMode::Template if slot.entry.secret => None,
                        SaveMode::Template => state.defaults.get(name),
                        SaveMode::Snapshot => state.resolved(name),
                    };
                    (
                        Arc::clone(&slot.entry),
                        slot.section.clone(),
                        slot.field.clone(),
                        value.cloned(),
                    )
                })
                .collect()
        };
        let mut entries = Vec::with_capacity(rows.len());
        for (entry, section, field, value) in rows {
            if mode == SaveMode::Snapshot
                && let Some(value) = &value
            {
                check_value(&entry, value).map_err(|kind| validation(&entry, kind))?;
            }
            entries.push(SaveEntry::new(
                entry.name.clone(),
                section,
                field,
                value,
                entry.secret,
                entry.description.clone(),
            ));
        }
        provider.save(&entries, mode)?;
        Ok(())
    }

    /// Returns the resolved values of registered, set keys with secrets hidden.
    ///
    /// A secret key maps to `String("***")`, a value that fails validation to
    /// `String("<invalid>")`; unset keys are omitted.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let token = ConfigKey::<String>::builder("TOKEN")
    ///     .default_value("hunter2".to_owned())
    ///     .secret()
    ///     .build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&token)?;
    /// assert_eq!(manager.redact()["TOKEN"], ConfigValue::String("***".to_owned()));
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn redact(&self) -> BTreeMap<String, ConfigValue> {
        self.redact_where(|_| true)
    }

    /// Like [`ConfigManager::redact`], limited to the keys of one section.
    ///
    /// The section name is matched case-insensitively against the upper-case
    /// names recorded for [`ConfigManager::save`]; an unknown section yields an
    /// empty map. Keys are reported by their full names.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::{ConfigKey, Section};
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let host = Section::new("db").key::<String>("host").default_value("h".to_owned()).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&host)?;
    /// assert_eq!(manager.redact_section("db").len(), 1);
    /// assert!(manager.redact_section("other").is_empty());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn redact_section(&self, name: &str) -> BTreeMap<String, ConfigValue> {
        let wanted = name.to_uppercase();
        self.redact_where(|slot| slot.section == wanted)
    }

    /// Reports whether a registered key is flagged secret.
    ///
    /// Returns `None` when no key of that name is registered. The answer comes
    /// from the key's descriptor, not from its value: a secret key reports
    /// `Some(true)` whether it is set or not (with or without a default), and a
    /// plain key whose value happens to read `***` reports `Some(false)`.
    /// Nothing about the value is exposed.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let token = ConfigKey::<String>::builder("TOKEN").secret().build()?;
    /// let host = ConfigKey::<String>::builder("HOST").default_value("***".to_owned()).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&token)?;
    /// manager.register(&host)?;
    /// assert_eq!(manager.is_secret("TOKEN"), Some(true));
    /// assert_eq!(manager.is_secret("HOST"), Some(false));
    /// assert_eq!(manager.is_secret("MISSING"), None);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn is_secret(&self, name: &str) -> Option<bool> {
        self.read().keys.get(name).map(|slot| slot.entry.secret)
    }

    fn redact_where(&self, keep: impl Fn(&Slot) -> bool) -> BTreeMap<String, ConfigValue> {
        let masked = || ConfigValue::String("***".to_owned());
        // `Err` is already final (a secret is masked inside the lock without
        // cloning its value); `Ok` still needs its validation outside the lock.
        let rows: Vec<(String, RedactRow)> = {
            let state = self.read();
            state
                .order
                .iter()
                .filter_map(|name| {
                    let slot = state.keys.get(name);
                    if slot.is_some_and(|slot| !keep(slot)) {
                        return None;
                    }
                    let value = state.resolved(name)?;
                    let row = match slot {
                        // No metadata cannot happen; fail closed.
                        None => Err(masked()),
                        Some(slot) if slot.entry.secret => Err(masked()),
                        Some(slot) => Ok((Arc::clone(&slot.entry), value.clone())),
                    };
                    Some((name.clone(), row))
                })
                .collect()
        };
        rows.into_iter()
            .map(|(name, row)| {
                let shown = match row {
                    Err(shown) => shown,
                    Ok((entry, value)) if check_value(&entry, &value).is_err() => {
                        ConfigValue::String("<invalid>".to_owned())
                    }
                    Ok((_, value)) => value,
                };
                (name, shown)
            })
            .collect()
    }
}

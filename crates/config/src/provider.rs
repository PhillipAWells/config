//! The configuration provider abstraction.
//!
//! A [`ConfigProvider`] is a synchronous source and sink of raw configuration
//! values. The trait is object-safe and has no `Send` bound, so a provider that
//! wraps a non-thread-safe host handle (for example browser storage) can
//! implement it. Providers are borrowed for one call and never stored by the
//! manager.
//!
//! # Example
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pawells_config::error::ProviderError;
//! use pawells_config::provider::{ConfigProvider, SaveEntry, SaveMode};
//! use pawells_config::value::ConfigValue;
//!
//! struct Fixed;
//!
//! impl ConfigProvider for Fixed {
//!     fn name(&self) -> &str {
//!         "fixed"
//!     }
//!
//!     fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
//!         let mut map = BTreeMap::new();
//!         map.insert("APP_PORT".to_owned(), ConfigValue::Int(8080));
//!         Ok(map)
//!     }
//!
//!     fn save(&self, _entries: &[SaveEntry], _mode: SaveMode) -> Result<(), ProviderError> {
//!         Err(ProviderError::Unsupported { provider: "fixed" })
//!     }
//! }
//!
//! let provider: &dyn ConfigProvider = &Fixed;
//! let loaded = provider.load()?;
//! assert_eq!(loaded.get("APP_PORT"), Some(&ConfigValue::Int(8080)));
//! # Ok::<(), ProviderError>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;

use crate::error::{ProviderError, ValidationKind};
use crate::value::ConfigValue;

/// A synchronous source and sink of raw configuration values.
///
/// The trait is object-safe (`&dyn ConfigProvider` works) and carries no
/// `Send` or `Sync` bound. Any crate may implement it.
///
/// A provider that persists to untrusted media must not write the value of an
/// entry whose [`SaveEntry::is_secret`] is `true`. In [`SaveMode::Template`]
/// the manager never hands a provider a secret value: a secret entry arrives
/// with `value: None`, and the provider renders its placeholder (if any) from
/// `is_secret`.
pub trait ConfigProvider {
    /// A short, stable name for this provider, used in warnings and diagnostics.
    fn name(&self) -> &str;

    /// Reads every value the provider can supply, keyed by configuration key name.
    ///
    /// # Errors
    ///
    /// Returns a [`ProviderError`] when the backing medium cannot be read or
    /// its content cannot be parsed.
    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError>;

    /// Reads every value like [`load`](Self::load), each with the text it was
    /// typed from when the provider types text best-effort.
    ///
    /// [`ConfigManager::register_provider`](crate::manager::ConfigManager::register_provider)
    /// calls this method. When a key rejects the typed value and the value
    /// carries its original text, the manager tries that text as a
    /// [`ConfigValue::String`], so a `String` key still receives `123456`,
    /// `true`, `null` or `007` exactly as written. The default wraps
    /// [`load`](Self::load) with no text, which is right for a provider whose
    /// values are typed at the source (JSON, memory). A provider that
    /// overrides it must return the same values as `load`.
    ///
    /// # Errors
    ///
    /// The errors of [`load`](Self::load).
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pawells_config::error::ProviderError;
    /// use pawells_config::memory::MemoryProvider;
    /// use pawells_config::provider::ConfigProvider;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let provider = MemoryProvider::new("mem").with("PORT", ConfigValue::Int(80));
    /// let loaded = provider.load_with_text()?;
    /// assert_eq!(loaded["PORT"].value, ConfigValue::Int(80));
    /// assert_eq!(loaded["PORT"].text, None);
    /// # Ok::<(), ProviderError>(())
    /// ```
    fn load_with_text(&self) -> Result<BTreeMap<String, LoadedValue>, ProviderError> {
        Ok(self
            .load()?
            .into_iter()
            .map(|(key, value)| (key, LoadedValue::new(value)))
            .collect())
    }

    /// Writes `entries` to the backing medium according to `mode`.
    ///
    /// # Errors
    ///
    /// Returns a [`ProviderError`] when the medium cannot be written, a key is
    /// not representable, or the provider does not support saving.
    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError>;
}

/// One value of [`ConfigProvider::load_with_text`]: the typed value and, when
/// it was typed from text that it does not reproduce, that original text.
///
/// `text` is `None` for a value typed at the source and for text that loaded
/// as the identical [`ConfigValue::String`]. The [`fmt::Debug`] output shows
/// the value's type name and whether text is present, never a value.
///
/// # Examples
///
/// ```
/// use pawells_config::provider::LoadedValue;
/// use pawells_config::value::ConfigValue;
///
/// let loaded = LoadedValue::with_text(ConfigValue::Int(7), "007");
/// assert_eq!(loaded.text.as_deref(), Some("007"));
/// assert!(!format!("{loaded:?}").contains("007"));
/// assert_eq!(LoadedValue::new(ConfigValue::Bool(true)).text, None);
/// ```
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct LoadedValue {
    /// The typed value, as [`ConfigProvider::load`] returns it.
    pub value: ConfigValue,
    /// The text `value` was typed from, if it differs from `value`.
    pub text: Option<String>,
}

impl LoadedValue {
    /// A value typed at the source, with no original text.
    #[must_use]
    pub const fn new(value: ConfigValue) -> Self {
        Self { value, text: None }
    }

    /// A value typed from `text`.
    #[must_use]
    pub fn with_text(value: ConfigValue, text: impl Into<String>) -> Self {
        Self {
            value,
            text: Some(text.into()),
        }
    }
}

impl fmt::Debug for LoadedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedValue")
            .field("value", &format_args!("<{}>", self.value.type_name()))
            .field("has_text", &self.text.is_some())
            .finish()
    }
}

/// What [`ConfigProvider::save`] should write for each entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SaveMode {
    /// Write the registered defaults. Secret values are never written:
    /// [`ConfigManager::save`](crate::manager::ConfigManager::save) passes a
    /// secret entry with `value: None`.
    Template,
    /// Write the currently resolved values.
    Snapshot,
}

/// One configuration key handed to [`ConfigProvider::save`].
///
/// `section` is the empty string when the key belongs to no section; in that
/// case `field` equals `key`. The [`fmt::Debug`] output never shows the value of
/// a secret entry.
///
/// # Example
///
/// ```
/// use pawells_config::provider::SaveEntry;
/// use pawells_config::value::ConfigValue;
///
/// let entry = SaveEntry::new(
///     "DB_PASSWORD",
///     "DB",
///     "PASSWORD",
///     Some(ConfigValue::String("hunter2".to_owned())),
///     true,
///     None,
/// );
/// assert!(!format!("{entry:?}").contains("hunter2"));
/// ```
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct SaveEntry {
    /// Full key name.
    pub key: String,
    /// Section name, or the empty string for none.
    pub section: String,
    /// Field name within the section; equals `key` when `section` is empty.
    pub field: String,
    /// The value to write, or `None` when the key has no value.
    pub value: Option<ConfigValue>,
    /// Whether the value is secret and must not reach untrusted media.
    pub is_secret: bool,
    /// Human-readable description, if the key has one.
    pub description: Option<String>,
}

impl SaveEntry {
    /// Starts a builder for `key`: no section (the field equals the key), no
    /// value, not secret, no description.
    #[must_use]
    pub fn builder(key: impl Into<String>) -> SaveEntryBuilder {
        let key = key.into();
        SaveEntryBuilder {
            entry: Self {
                field: key.clone(),
                key,
                section: String::new(),
                value: None,
                is_secret: false,
                description: None,
            },
        }
    }

    /// Builds a save entry.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        section: impl Into<String>,
        field: impl Into<String>,
        value: Option<ConfigValue>,
        is_secret: bool,
        description: Option<String>,
    ) -> Self {
        Self {
            key: key.into(),
            section: section.into(),
            field: field.into(),
            value,
            is_secret,
            description,
        }
    }
}

/// Builder for a [`SaveEntry`], named after the key it describes.
///
/// # Examples
///
/// ```
/// use pawells_config::provider::SaveEntry;
/// use pawells_config::value::ConfigValue;
///
/// let entry = SaveEntry::builder("DB_PASSWORD")
///     .section("DB")
///     .field("PASSWORD")
///     .value(ConfigValue::String("hunter2".to_owned()))
///     .secret(true)
///     .build();
/// assert_eq!(entry.section, "DB");
/// assert!(entry.is_secret);
/// ```
#[derive(Clone, PartialEq)]
pub struct SaveEntryBuilder {
    entry: SaveEntry,
}

impl SaveEntryBuilder {
    /// Sets the section name.
    #[must_use]
    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.entry.section = section.into();
        self
    }

    /// Sets the field name within the section.
    #[must_use]
    pub fn field(mut self, field: impl Into<String>) -> Self {
        self.entry.field = field.into();
        self
    }

    /// Sets the value to write.
    #[must_use]
    pub fn value(mut self, value: ConfigValue) -> Self {
        self.entry.value = Some(value);
        self
    }

    /// Marks the value as secret.
    #[must_use]
    pub fn secret(mut self, is_secret: bool) -> Self {
        self.entry.is_secret = is_secret;
        self
    }

    /// Sets the human-readable description.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.entry.description = Some(description.into());
        self
    }

    /// Finishes the entry.
    #[must_use]
    pub fn build(self) -> SaveEntry {
        self.entry
    }
}

impl fmt::Debug for SaveEntryBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SaveEntryBuilder")
            .field(&self.entry)
            .finish()
    }
}

impl fmt::Debug for SaveEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("SaveEntry");
        debug
            .field("key", &self.key)
            .field("section", &self.section)
            .field("field", &self.field);
        if self.is_secret {
            debug.field("value", &format_args!("<redacted>"));
        } else {
            debug.field("value", &self.value);
        }
        debug
            .field("is_secret", &self.is_secret)
            .field("description", &self.description)
            .finish()
    }
}

/// A warning that a provider supplied a value for a registered key that failed
/// validation and was skipped.
///
/// It names the key, the provider and why the value was rejected; it never
/// carries the value. It is `#[non_exhaustive]`: build one with
/// [`ValidationWarning::new`].
///
/// # Example
///
/// ```
/// use pawells_config::error::ValidationKind;
/// use pawells_config::provider::ValidationWarning;
///
/// let warning = ValidationWarning::new("APP_PORT", "env", ValidationKind::OutOfRange);
/// assert_eq!(warning.key, "APP_PORT");
/// assert_eq!(warning.kind, ValidationKind::OutOfRange);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidationWarning {
    /// Name of the key whose provider value was rejected.
    pub key: String,
    /// Name of the provider that supplied the rejected value.
    pub provider: String,
    /// Why the value was rejected. Value-free; a secret key's validator
    /// message is already dropped.
    pub kind: ValidationKind,
}

impl ValidationWarning {
    /// Builds a warning for `key` from `provider`, rejected because of `kind`.
    #[must_use]
    pub fn new(key: impl Into<String>, provider: impl Into<String>, kind: ValidationKind) -> Self {
        Self {
            key: key.into(),
            provider: provider.into(),
            kind,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTINEL: &str = "s3cr3t-sentinel-value";

    #[test]
    fn builder_defaults_mirror_a_sectionless_entry_and_redact_secrets() {
        let entry = SaveEntry::builder("K").build();
        assert_eq!(entry, SaveEntry::new("K", "", "K", None, false, None));

        let builder = SaveEntry::builder("K")
            .section("S")
            .field("F")
            .value(ConfigValue::String(SENTINEL.to_owned()))
            .secret(true)
            .description("d");
        assert!(!format!("{builder:?}").contains(SENTINEL));
        let entry = builder.build();
        assert_eq!(
            entry,
            SaveEntry::new(
                "K",
                "S",
                "F",
                Some(ConfigValue::String(SENTINEL.to_owned())),
                true,
                Some("d".to_owned())
            )
        );
    }

    struct Tiny;

    impl ConfigProvider for Tiny {
        fn name(&self) -> &str {
            "tiny"
        }

        fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
            let mut map = BTreeMap::new();
            map.insert("A".to_owned(), ConfigValue::Bool(true));
            Ok(map)
        }

        fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError> {
            if entries.is_empty() || mode == SaveMode::Snapshot {
                Ok(())
            } else {
                Err(ProviderError::Serialization)
            }
        }
    }

    #[test]
    fn dyn_provider_is_usable() {
        let provider: Box<dyn ConfigProvider> = Box::new(Tiny);
        assert_eq!(provider.name(), "tiny");
        assert_eq!(
            provider.load().unwrap().get("A"),
            Some(&ConfigValue::Bool(true))
        );
        let entry = SaveEntry::new("A", "", "A", None, false, None);
        assert!(provider.save(&[], SaveMode::Template).is_ok());
        assert_eq!(
            provider.save(std::slice::from_ref(&entry), SaveMode::Template),
            Err(ProviderError::Serialization)
        );
        assert!(provider.save(&[entry], SaveMode::Snapshot).is_ok());
    }

    #[test]
    fn secret_entry_debug_is_redacted() {
        let entry = SaveEntry::new(
            "API_TOKEN",
            "API",
            "TOKEN",
            Some(ConfigValue::String(SENTINEL.to_owned())),
            true,
            Some("token".to_owned()),
        );
        let text = format!("{entry:?}");
        assert!(!text.contains(SENTINEL));
        assert!(text.contains("<redacted>"));
        assert!(text.contains("API_TOKEN"));
        assert!(!format!("{entry:#?}").contains(SENTINEL));
    }

    #[test]
    fn non_secret_entry_debug_shows_value() {
        let entry = SaveEntry::new(
            "APP_NAME",
            "",
            "APP_NAME",
            Some(ConfigValue::String("visible-value".to_owned())),
            false,
            None,
        );
        let text = format!("{entry:?}");
        assert!(text.contains("visible-value"));
        assert!(!text.contains("<redacted>"));
    }

    #[test]
    fn loaded_value_debug_is_value_free_and_default_load_has_no_text() {
        let loaded = LoadedValue::with_text(ConfigValue::Int(7), SENTINEL);
        let text = format!("{loaded:?}");
        assert!(!text.contains(SENTINEL));
        assert_eq!(text, "LoadedValue { value: <int>, has_text: true }");
        let all = Tiny.load_with_text().unwrap();
        assert_eq!(all["A"], LoadedValue::new(ConfigValue::Bool(true)));
    }

    #[test]
    fn validation_warning_has_no_value() {
        let warning = ValidationWarning::new("APP_PORT", "env", ValidationKind::Rejected(None));
        assert_eq!(warning.key, "APP_PORT");
        assert_eq!(warning.provider, "env");
        assert_eq!(warning.kind, ValidationKind::Rejected(None));
        assert_eq!(
            format!("{warning:?}"),
            "ValidationWarning { key: \"APP_PORT\", provider: \"env\", kind: Rejected(None) }"
        );
    }
}

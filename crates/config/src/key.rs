//! Configuration keys.
//!
//! A [`ConfigKey<T>`] is a typed descriptor: a name, an optional default, an
//! optional validator, a secret flag, a description and an optional [`Section`].
//! Keys are built with [`ConfigKeyBuilder`], which rejects unusable names at
//! [`ConfigKeyBuilder::build`] instead of at save time.
//!
//! Every `build` draws a fresh [`KeyId`]. Cloning a key keeps its id, so the
//! manager can tell "the same key registered again" from "a different key that
//! happens to share a name". Define each key once, for example in a
//! `LazyLock` static.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{ConfigError, ValidationKind};
use crate::value::{ConfigValue, FromConfigValue, IntoConfigValue};

static NEXT_KEY_ID: AtomicU64 = AtomicU64::new(0);

/// Identity of one built key.
///
/// Every [`ConfigKeyBuilder::build`] draws a fresh id; cloning a key keeps it.
/// There is no public constructor.
///
/// # Examples
///
/// ```
/// use pawells_config::key::ConfigKey;
///
/// # fn main() -> Result<(), pawells_config::error::ConfigError> {
/// let a = ConfigKey::<String>::builder("NAME").build()?;
/// let b = ConfigKey::<String>::builder("NAME").build()?;
/// assert_eq!(a.id(), a.clone().id());
/// assert_ne!(a.id(), b.id());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(u64);

impl KeyId {
    fn next() -> Self {
        Self(NEXT_KEY_ID.fetch_add(1, Ordering::Relaxed))
    }
}

/// A named group of keys sharing a prefix.
///
/// A key made with [`Section::key`] is named `<PREFIX><field>`, where the
/// prefix is the section name in upper case followed by `_` and the field is
/// kept as written.
///
/// # Examples
///
/// ```
/// use pawells_config::key::Section;
///
/// # fn main() -> Result<(), pawells_config::error::ConfigError> {
/// let database = Section::new("database");
/// let host = database.key::<String>("host").build()?;
/// assert_eq!(host.name(), "DATABASE_host");
/// assert_eq!(database.prefix(), "DATABASE_");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    name: String,
    prefix: String,
}

impl Section {
    /// Creates a section. The prefix is `name.to_uppercase() + "_"`.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            prefix: format!("{}_", name.to_uppercase()),
        }
    }

    /// The section name as written.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The key-name prefix: the upper-case section name followed by `_`.
    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Starts a key named `<PREFIX><field>` that belongs to this section.
    #[must_use]
    pub fn key<T>(&self, field: &str) -> ConfigKeyBuilder<T>
    where
        T: FromConfigValue + IntoConfigValue + 'static,
    {
        let mut builder = ConfigKey::builder(format!("{}{field}", self.prefix));
        builder.section = Some(self.clone());
        builder
    }
}

/// Type-erased validator: converts to the key's type, then runs the user check.
pub(crate) type Validator = Arc<dyn Fn(&ConfigValue) -> Result<(), ValidationKind> + Send + Sync>;

/// The erased key data the manager stores.
pub(crate) struct KeyEntry {
    pub(crate) name: String,
    pub(crate) id: KeyId,
    /// The default encoded as a [`ConfigValue`], if the key has one.
    pub(crate) default: Option<ConfigValue>,
    pub(crate) secret: bool,
    pub(crate) description: Option<String>,
    pub(crate) section: Option<Section>,
    validator: Validator,
}

impl KeyEntry {
    /// Runs the conversion to the key's type and the user validator.
    pub(crate) fn validate(&self, value: &ConfigValue) -> Result<(), ValidationKind> {
        let _running = InValidator::enter();
        (self.validator)(value)
    }
}

thread_local! {
    /// How many key validators (and conversions that run one) are active on
    /// this thread, across every key and manager.
    static IN_VALIDATOR: Cell<usize> = const { Cell::new(0) };
}

/// Whether a key validator is running on this thread.
///
/// `ConfigManager::pace` reads it so that a manager call made from inside a
/// validator never waits for the mutation turn.
pub(crate) fn in_validator() -> bool {
    IN_VALIDATOR.with(|depth| depth.get() > 0)
}

/// Marks this thread as running a key validator until dropped, also when the
/// validator panics.
struct InValidator;

impl InValidator {
    fn enter() -> Self {
        IN_VALIDATOR.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self
    }
}

impl Drop for InValidator {
    fn drop(&mut self) {
        IN_VALIDATOR.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

impl fmt::Debug for KeyEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyEntry")
            .field("name", &self.name)
            .field("id", &self.id)
            .field("has_default", &self.default.is_some())
            .field("secret", &self.secret)
            .field("section", &self.section)
            .finish_non_exhaustive()
    }
}

/// A typed configuration key.
///
/// `ConfigKey<T>` is `Send + Sync` and cheap to clone for every `T`: it holds
/// the erased key data behind an `Arc` and `T` only as a marker.
///
/// # Examples
///
/// ```
/// use pawells_config::key::ConfigKey;
///
/// # fn main() -> Result<(), pawells_config::error::ConfigError> {
/// let port = ConfigKey::<u16>::builder("PORT")
///     .default_value(8080)
///     .validate(|p| if *p >= 1024 { Ok(()) } else { Err("privileged port".into()) })
///     .description("Listen port")
///     .build()?;
/// assert_eq!(port.name(), "PORT");
/// assert!(!port.is_secret());
/// # Ok(())
/// # }
/// ```
pub struct ConfigKey<T> {
    entry: Arc<KeyEntry>,
    /// The user check, run on the converted `T` by the typed reads.
    check: Option<UserValidator<T>>,
    _type: PhantomData<fn() -> T>,
}

mod sealed {
    pub trait Sealed {}
}

/// Anything that names a configuration key: a `&str` or a `&ConfigKey<T>`.
///
/// Sealed: it exists so a method can take either form of key reference.
/// [`ConfigManager::disable_live_reads`](crate::manager::ConfigManager::disable_live_reads) and
/// [`ConfigManager::is_live_read_enabled`](crate::manager::ConfigManager::is_live_read_enabled)
/// use it.
///
/// # Examples
///
/// ```
/// use pawells_config::key::{AsKeyName, ConfigKey};
///
/// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
/// assert_eq!((&key).key_name(), "PORT");
/// assert_eq!("PORT".key_name(), "PORT");
/// # Ok::<(), pawells_config::error::ConfigError>(())
/// ```
pub trait AsKeyName: sealed::Sealed {
    /// The key name.
    fn key_name(&self) -> &str;
}

impl sealed::Sealed for &str {}

impl AsKeyName for &str {
    fn key_name(&self) -> &str {
        self
    }
}

impl<T> sealed::Sealed for &ConfigKey<T> {}

impl<T> AsKeyName for &ConfigKey<T> {
    fn key_name(&self) -> &str {
        self.name()
    }
}

impl<T> Clone for ConfigKey<T> {
    fn clone(&self) -> Self {
        Self {
            entry: Arc::clone(&self.entry),
            check: self.check.clone(),
            _type: PhantomData,
        }
    }
}

impl<T> fmt::Debug for ConfigKey<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never prints the default: it may be a secret.
        f.debug_struct("ConfigKey")
            .field("name", &self.entry.name)
            .field("id", &self.entry.id)
            .field("secret", &self.entry.secret)
            .finish_non_exhaustive()
    }
}

impl<T> ConfigKey<T> {
    /// The key name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.entry.name
    }

    /// The identity drawn when this key was built.
    #[must_use]
    pub fn id(&self) -> KeyId {
        self.entry.id
    }

    /// Whether values of this key are redacted.
    #[must_use]
    pub fn is_secret(&self) -> bool {
        self.entry.secret
    }

    /// The description, if any.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.entry.description.as_deref()
    }

    /// The section this key belongs to, if it was made with [`Section::key`].
    #[must_use]
    pub fn section(&self) -> Option<&Section> {
        self.entry.section.as_ref()
    }

    /// The shared erased entry the manager stores.
    pub(crate) fn entry(&self) -> &Arc<KeyEntry> {
        &self.entry
    }
}

impl<T: FromConfigValue> ConfigKey<T> {
    /// Rejects non-finite floats, converts the value to `T` once and runs the
    /// user check on the result.
    ///
    /// The typed reads use this instead of the erased validator, which would
    /// convert a second time. The checks, their order and the error kinds are
    /// the same as [`KeyEntry::validate`] after the manager's finite check.
    pub(crate) fn convert(&self, value: &ConfigValue) -> Result<T, ValidationKind> {
        value
            .check_finite()
            .map_err(ValidationKind::from_value_error)?;
        let typed = T::from_config_value(value).map_err(ValidationKind::from_value_error)?;
        if let Some(check) = &self.check {
            let _running = InValidator::enter();
            check(&typed).map_err(|msg| ValidationKind::rejected(msg, self.entry.secret))?;
        }
        Ok(typed)
    }
}

impl<T> ConfigKey<T>
where
    T: FromConfigValue + IntoConfigValue + 'static,
{
    /// Starts building a key with the given name.
    #[must_use]
    pub fn builder(name: impl Into<String>) -> ConfigKeyBuilder<T> {
        ConfigKeyBuilder {
            name: name.into(),
            default: None,
            validator: None,
            secret: false,
            description: None,
            section: None,
        }
    }
}

type UserValidator<T> = Arc<dyn Fn(&T) -> Result<(), String> + Send + Sync>;

/// Builder for a [`ConfigKey`].
///
/// # Examples
///
/// ```
/// use pawells_config::key::ConfigKey;
///
/// # fn main() -> Result<(), pawells_config::error::ConfigError> {
/// let token = ConfigKey::<String>::builder("API_TOKEN").secret().build()?;
/// assert!(token.is_secret());
/// assert!(ConfigKey::<String>::builder("BAD NAME").build().is_err());
/// # Ok(())
/// # }
/// ```
pub struct ConfigKeyBuilder<T> {
    name: String,
    default: Option<ConfigValue>,
    validator: Option<UserValidator<T>>,
    secret: bool,
    description: Option<String>,
    section: Option<Section>,
}

impl<T> fmt::Debug for ConfigKeyBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigKeyBuilder")
            .field("name", &self.name)
            .field("secret", &self.secret)
            .finish_non_exhaustive()
    }
}

impl<T> ConfigKeyBuilder<T>
where
    T: FromConfigValue + IntoConfigValue + 'static,
{
    /// Sets the default, encoded to its canonical [`ConfigValue`] now.
    ///
    /// The manager validates it when the key is registered.
    #[must_use]
    pub fn default_value(mut self, value: T) -> Self {
        self.default = Some(value.into_config_value());
        self
    }

    /// Sets a validator run after conversion to `T`. An `Err` message is kept
    /// in the resulting error only for non-secret keys.
    #[must_use]
    pub fn validate(
        mut self,
        f: impl Fn(&T) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.validator = Some(Arc::new(f));
        self
    }

    /// Marks the key secret: masked by `ConfigManager::redact`, hidden in `Debug`, blanked by
    /// `SaveMode::Template`, and validator messages are dropped from errors. A
    /// `SaveMode::Snapshot` still carries the value to the provider.
    #[must_use]
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Sets the description written by providers that save one.
    #[must_use]
    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }

    /// Builds the key, drawing a fresh [`KeyId`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidKey`] if the name is empty or contains
    /// `=`, `#`, whitespace or a control character.
    pub fn build(self) -> Result<ConfigKey<T>, ConfigError> {
        if !is_valid_name(&self.name) {
            return Err(ConfigError::InvalidKey { key: self.name });
        }
        let secret = self.secret;
        let check = self.validator;
        let user = check.clone();
        let validator: Validator = Arc::new(move |value: &ConfigValue| {
            let typed = T::from_config_value(value).map_err(ValidationKind::from_value_error)?;
            match &user {
                Some(check) => check(&typed).map_err(|msg| ValidationKind::rejected(msg, secret)),
                None => Ok(()),
            }
        });
        Ok(ConfigKey {
            entry: Arc::new(KeyEntry {
                name: self.name,
                id: KeyId::next(),
                default: self.default,
                secret,
                description: self.description,
                section: self.section,
                validator,
            }),
            check,
            _type: PhantomData,
        })
    }
}

/// Whether `name` is usable as a key name: non-empty, with no `=`, `#`,
/// whitespace or control character.
pub(crate) fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c == '=' || c == '#' || c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn invalid_names_rejected() {
        for bad in [
            "", "A=B", "A B", " A", "A\tB", "A\nB", "A#B", "A\u{0}B", "A\u{a0}B",
        ] {
            let err = ConfigKey::<String>::builder(bad).build().unwrap_err();
            assert_eq!(
                err,
                ConfigError::InvalidKey {
                    key: bad.to_owned()
                },
                "{bad:?}"
            );
        }
        for good in ["A", "a.b-c", "DATABASE_host", "x/y:z"] {
            assert!(ConfigKey::<String>::builder(good).build().is_ok(), "{good}");
        }
    }

    #[test]
    fn invalid_section_field_rejected() {
        let err = Section::new("db").key::<String>("a b").build().unwrap_err();
        assert!(matches!(err, ConfigError::InvalidKey { .. }));
        assert!(Section::new("").key::<String>("").build().is_ok());
    }

    #[test]
    fn ids_differ_across_builds_and_survive_clone() {
        let a = ConfigKey::<String>::builder("K").build().unwrap();
        let b = ConfigKey::<String>::builder("K").build().unwrap();
        assert_ne!(a.id(), b.id());
        assert_eq!(a.id(), a.clone().id());
        assert!(Arc::ptr_eq(a.entry(), a.clone().entry()));
    }

    #[test]
    fn section_prefix_and_field_naming() {
        let section = Section::new("database");
        assert_eq!(section.name(), "database");
        assert_eq!(section.prefix(), "DATABASE_");
        let key = section.key::<String>("Host").build().unwrap();
        assert_eq!(key.name(), "DATABASE_Host");
        assert_eq!(key.section(), Some(&section));
        let plain = ConfigKey::<String>::builder("PLAIN").build().unwrap();
        assert_eq!(plain.section(), None);
    }

    #[test]
    fn validator_wraps_conversion_and_user_check() {
        let key = ConfigKey::<u16>::builder("PORT")
            .validate(|p| {
                if *p >= 1024 {
                    Ok(())
                } else {
                    Err("privileged".to_owned())
                }
            })
            .build()
            .unwrap();
        let entry = key.entry();
        assert_eq!(entry.validate(&ConfigValue::Int(8080)), Ok(()));
        assert_eq!(entry.validate(&ConfigValue::String("8080".into())), Ok(()));
        assert_eq!(
            entry.validate(&ConfigValue::Int(80)),
            Err(ValidationKind::Rejected(Some("privileged".to_owned())))
        );
        assert_eq!(
            entry.validate(&ConfigValue::Int(70_000)),
            Err(ValidationKind::OutOfRange)
        );
        assert_eq!(
            entry.validate(&ConfigValue::Bool(true)),
            Err(ValidationKind::TypeMismatch {
                expected: "u16",
                found: "bool"
            })
        );
        let float = ConfigKey::<f64>::builder("F").build().unwrap();
        assert_eq!(
            float.entry().validate(&ConfigValue::Float(f64::NAN)),
            Err(ValidationKind::NonFinite)
        );
    }

    #[test]
    fn secret_rejection_message_is_dropped() {
        let reject = |msg: &'static str| move |_: &String| Err(msg.to_owned());
        let secret = ConfigKey::<String>::builder("S")
            .secret()
            .validate(reject("hunter2-too-short"))
            .build()
            .unwrap();
        let err = secret
            .entry()
            .validate(&ConfigValue::String("x".into()))
            .unwrap_err();
        assert_eq!(err, ValidationKind::Rejected(None));
        assert!(!format!("{err:?}{err}").contains("hunter2"));
        let open = ConfigKey::<String>::builder("O")
            .validate(reject("too short"))
            .build()
            .unwrap();
        assert_eq!(
            open.entry().validate(&ConfigValue::String("x".into())),
            Err(ValidationKind::Rejected(Some("too short".to_owned())))
        );
    }

    #[test]
    fn send_sync() {
        assert_send_sync::<ConfigKey<String>>();
        assert_send_sync::<ConfigKeyBuilder<String>>();
        assert_send_sync::<Section>();
        assert_send_sync::<KeyId>();
        assert_send_sync::<Arc<KeyEntry>>();
    }

    #[test]
    fn default_converts_to_canonical_value() {
        let port = ConfigKey::<u16>::builder("PORT")
            .default_value(8080)
            .build()
            .unwrap();
        assert_eq!(port.entry().default, Some(ConfigValue::Int(8080)));
        let empty = ConfigKey::<Vec<i64>>::builder("L")
            .default_value(Vec::new())
            .build()
            .unwrap();
        assert_eq!(empty.entry().default, Some(ConfigValue::StringList(vec![])));
        let none = ConfigKey::<Option<String>>::builder("N")
            .default_value(None)
            .build()
            .unwrap();
        assert_eq!(none.entry().default, Some(ConfigValue::Null));
        let unset = ConfigKey::<String>::builder("U").build().unwrap();
        assert_eq!(unset.entry().default, None);
    }

    #[test]
    fn metadata_and_debug_do_not_leak_default() {
        let key = ConfigKey::<String>::builder("TOKEN")
            .default_value("s3cr3t-default".to_owned())
            .secret()
            .description("A token")
            .build()
            .unwrap();
        assert!(key.is_secret());
        assert_eq!(key.description(), Some("A token"));
        assert!(!format!("{key:?}").contains("s3cr3t"));
        assert!(!format!("{:?}", key.entry()).contains("s3cr3t"));
    }
}

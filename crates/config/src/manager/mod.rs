//! The configuration manager that layers providers.
//!
//! [`ConfigManager`] stores registered keys and resolves every read through a
//! fixed three-tier precedence: the registered default, then the value supplied
//! by providers (layered in `register_provider` call order, last wins per key),
//! then an explicit override.
//!
//! The manager owns only data and `Arc` validators, so it is `Send + Sync` on
//! every target. Validators run with no lock held, so a validator may call back
//! into the manager, from its own thread or from a thread it does not wait
//! on. A poisoned lock is recovered; every mutation computes its
//! result first and commits it in one short write-lock section.
//!
//! # Examples
//!
//! ```
//! use pawells_config::key::ConfigKey;
//! use pawells_config::manager::{ConfigManager, Tier};
//!
//! let port = ConfigKey::<u16>::builder("PORT").default_value(8080).build()?;
//! let manager = ConfigManager::new();
//! manager.register(&port)?;
//! assert_eq!(manager.get(&port)?, 8080);
//! manager.set(&port, 9090)?;
//! assert_eq!(manager.get(&port)?, 9090);
//! assert_eq!(manager.get_from(&port, Tier::Default)?, 8080);
//! # Ok::<(), pawells_config::error::ConfigError>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
};
use std::thread::{self, ThreadId};

mod live_reads;
mod output;

use crate::error::{ConfigError, ValidationKind};
use crate::key::{ConfigKey, KeyEntry, KeyId, in_validator, is_valid_name};
use crate::live::LiveConfigProvider;
use crate::provider::{ConfigProvider, LoadedValue, ValidationWarning};
use crate::stats::{ConfigStats, Counters, Op};
use crate::value::{ConfigValue, FromConfigValue, IntoConfigValue};

/// A tier that can be written or read on its own.
///
/// The provider tier is filled only by
/// [`ConfigManager::register_provider`] and has no direct accessor.
///
/// # Examples
///
/// ```
/// use pawells_config::manager::Tier;
///
/// assert_ne!(Tier::Default, Tier::Override);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// The registered default tier (lowest precedence).
    Default,
    /// The explicit override tier (highest precedence).
    Override,
}

/// The tier or provider that supplies a key's resolved value.
///
/// Returned by [`ConfigManager::source_of`]. It never carries a value.
///
/// # Examples
///
/// ```
/// use pawells_config::manager::Source;
///
/// assert_ne!(Source::Default, Source::Override);
/// assert_eq!(Source::Provider("env".to_owned()), Source::Provider("env".to_owned()));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    /// The registered default.
    Default,
    /// The layered provider tier, supplied by the provider of this name (the
    /// last registered provider that supplied a valid value for the key).
    Provider(String),
    /// An explicit override set with `set` or `set_in`.
    Override,
}

type WarningHandler = Arc<dyn Fn(&ValidationWarning) + Send + Sync>;
type BoxedWarningHandler = Box<dyn Fn(&ValidationWarning) + Send + Sync>;

/// One registered key with its save layout, computed at registration.
struct Slot {
    entry: Arc<KeyEntry>,
    section: String,
    field: String,
}

struct State {
    keys: BTreeMap<String, Slot>,
    /// Key names in registration order.
    order: Vec<String>,
    /// Namespace prefix to upper-case section name.
    namespaces: BTreeMap<String, String>,
    defaults: BTreeMap<String, ConfigValue>,
    /// The layered provider tier, registered keys only.
    provided: BTreeMap<String, ConfigValue>,
    /// The provider name that supplied each entry of `provided`.
    provided_by: BTreeMap<String, String>,
    overrides: BTreeMap<String, ConfigValue>,
    /// Raw provider values (with their original text) for keys that are not
    /// registered yet, one layer per provider name in call order.
    raw: BTreeMap<String, Vec<(String, LoadedValue)>>,
    handler: Option<WarningHandler>,
    /// Keys opted in to live reads, with their providers.
    live: BTreeMap<String, Arc<dyn LiveConfigProvider>>,
    /// Whether a rejected provider value fails instead of being skipped.
    strict: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            keys: BTreeMap::new(),
            order: Vec::new(),
            namespaces: BTreeMap::new(),
            defaults: BTreeMap::new(),
            provided: BTreeMap::new(),
            provided_by: BTreeMap::new(),
            overrides: BTreeMap::new(),
            raw: BTreeMap::new(),
            handler: None,
            live: BTreeMap::new(),
            strict: true,
        }
    }

    fn resolved(&self, name: &str) -> Option<&ConfigValue> {
        self.overrides
            .get(name)
            .or_else(|| self.provided.get(name))
            .or_else(|| self.defaults.get(name))
    }

    fn tier_mut(&mut self, tier: Tier) -> &mut BTreeMap<String, ConfigValue> {
        match tier {
            Tier::Default => &mut self.defaults,
            Tier::Override => &mut self.overrides,
        }
    }

    fn slot_for(&self, name: &str, id: KeyId) -> Result<&Slot, ConfigError> {
        let slot = self
            .keys
            .get(name)
            .ok_or_else(|| ConfigError::NotRegistered {
                key: name.to_owned(),
            })?;
        if slot.entry.id == id {
            Ok(slot)
        } else {
            Err(ConfigError::Registration {
                key: name.to_owned(),
            })
        }
    }

    /// Splits `name` by the longest registered prefix that leaves a non-empty field.
    ///
    /// Looks up the proper prefixes of `name`, longest first, so the cost is
    /// bounded by the name length rather than the number of namespaces.
    fn layout(&self, name: &str) -> (String, String) {
        (1..name.len())
            .rev()
            .filter_map(|end| Some((name.get(..end)?, name.get(end..)?)))
            .find_map(|(prefix, field)| {
                let section = self.namespaces.get(prefix)?;
                Some((section.clone(), field.to_owned()))
            })
            .unwrap_or_else(|| (String::new(), name.to_owned()))
    }

    /// Looks up a registered key and one of its values, checking the
    /// [`KeyId`] when one is given; `tier: None` is the resolved value.
    fn lookup(
        &self,
        name: &str,
        id: Option<KeyId>,
        tier: Option<Tier>,
    ) -> Result<(&Slot, &ConfigValue), ConfigError> {
        let slot = self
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
        let value = match tier {
            None => self.resolved(name),
            Some(Tier::Default) => self.defaults.get(name),
            Some(Tier::Override) => self.overrides.get(name),
        };
        value
            .map(|value| (slot, value))
            .ok_or_else(|| ConfigError::NotSet {
                key: name.to_owned(),
            })
    }

    /// Commits the registration of a key whose default and raw provider
    /// layers were validated outside the lock.
    ///
    /// The caller has checked under this lock that the name is unregistered
    /// and its raw layers are unchanged; `verdicts` holds one result per layer.
    /// Strict mode fails for the first rejected layer, and a section prefix
    /// bound to another section fails, both before anything changes.
    /// Returns the warnings of the rejected layers.
    fn insert_key(
        &mut self,
        entry: &Arc<KeyEntry>,
        layers: Option<&Vec<(String, LoadedValue)>>,
        verdicts: Vec<Verdict>,
    ) -> Result<Vec<ValidationWarning>, ConfigError> {
        if self.strict
            && let Some(((provider, _), Err(kind))) = layers
                .into_iter()
                .flatten()
                .zip(&verdicts)
                .find(|(_, verdict)| verdict.is_err())
        {
            return Err(ConfigError::ProviderValue {
                key: entry.name.clone(),
                provider: provider.clone(),
                kind: kind.clone(),
            });
        }
        let own = entry
            .section
            .as_ref()
            .filter(|section| !section.name().is_empty())
            .map(|section| (section.prefix().to_owned(), section.name().to_uppercase()));
        if let Some((prefix, section)) = &own
            && self
                .namespaces
                .get(prefix)
                .is_some_and(|bound| bound != section)
        {
            return Err(ConfigError::Registration {
                key: entry.name.clone(),
            });
        }
        if let Some((prefix, section)) = own {
            self.namespaces.entry(prefix).or_insert(section);
        }
        let (section, field) = self.layout(&entry.name);
        self.keys.insert(
            entry.name.clone(),
            Slot {
                entry: Arc::clone(entry),
                section,
                field,
            },
        );
        self.order.push(entry.name.clone());
        if let Some(default) = &entry.default {
            self.defaults.insert(entry.name.clone(), default.clone());
        }
        let mut warnings = Vec::new();
        let mut top = None;
        if let Some(layers) = self.raw.remove(&entry.name) {
            for ((provider, loaded), verdict) in layers.into_iter().zip(verdicts) {
                match verdict {
                    // The last valid layer wins.
                    Ok(text) => {
                        top = Some((provider, text.unwrap_or(loaded.value)));
                    }
                    Err(kind) => {
                        warnings.push(ValidationWarning::new(entry.name.clone(), provider, kind));
                    }
                }
            }
        }
        if let Some((provider, value)) = top {
            self.provided_by.insert(entry.name.clone(), provider);
            self.provided.insert(entry.name.clone(), value);
        }
        Ok(warnings)
    }

    /// Whether every loaded key still has the registration it had when the
    /// snapshot was taken (`entries` is aligned with `loaded`).
    fn same_entries(
        &self,
        loaded: &BTreeMap<String, LoadedValue>,
        entries: &[Option<Arc<KeyEntry>>],
    ) -> bool {
        loaded
            .keys()
            .zip(entries)
            .all(|(key, entry)| match (self.keys.get(key), entry) {
                (None, None) => true,
                (Some(slot), Some(entry)) => Arc::ptr_eq(&slot.entry, entry),
                _ => false,
            })
    }

    /// Commits a provider's loaded values, validated outside the lock.
    ///
    /// Valid values of registered keys enter the provider tier, rejected ones
    /// become warnings (strict mode: the first one fails the call before
    /// anything changes), and values of unregistered keys replace this
    /// provider's raw layer and move it to the top. `verdicts` is aligned with
    /// `loaded`, which is consumed so the commit moves keys and values instead
    /// of cloning them.
    fn apply_provider(
        &mut self,
        provider: &str,
        loaded: BTreeMap<String, LoadedValue>,
        verdicts: Vec<Option<Verdict>>,
    ) -> Result<Vec<ValidationWarning>, ConfigError> {
        if self.strict {
            // All or nothing: the first rejected value (in key order) fails the call.
            for (key, verdict) in loaded.keys().zip(&verdicts) {
                if let Some(Err(kind)) = verdict {
                    return Err(ConfigError::ProviderValue {
                        key: key.clone(),
                        provider: provider.to_owned(),
                        kind: kind.clone(),
                    });
                }
            }
        }
        let mut warnings = Vec::new();
        for ((key, value), verdict) in loaded.into_iter().zip(verdicts) {
            match verdict {
                Some(Ok(text)) => {
                    self.provided_by.insert(key.clone(), provider.to_owned());
                    self.provided.insert(key, text.unwrap_or(value.value));
                }
                Some(Err(kind)) => {
                    warnings.push(ValidationWarning::new(key, provider, kind));
                }
                None => {
                    let layers = self.raw.entry(key).or_default();
                    layers.retain(|(name, _)| name != provider);
                    layers.push((provider.to_owned(), value));
                }
            }
        }
        Ok(warnings)
    }
}

/// Optimistic attempts of [`ConfigManager::register`] and
/// [`ConfigManager::register_provider`] before the call takes the manager's
/// mutation turn.
///
/// Each attempt validates a snapshot outside the lock and commits only if the
/// snapshot is still current; a concurrent mutation makes it retry. After this
/// many attempts the call takes the turn, which makes every other top-level
/// `register` and `register_provider` call wait, so only calls made from
/// inside validators can still change what it read.
///
/// The turn only paces callers; it never blocks a caller while its holder runs
/// a key validator (see [`ConfigManager::validating`]), because that validator
/// may itself wait for another thread's `register`.
const OPTIMISTIC_ATTEMPTS: usize = 8;

/// A live provider and the value to write through to it, read by
/// [`ConfigManager::commit`] in its write-lock section.
type WriteThrough = (Arc<dyn LiveConfigProvider>, ConfigValue);

/// The held mutation turn; dropping it hands the turn back and wakes the
/// waiting callers, also when a validator panics.
struct Turn<'a> {
    manager: &'a ConfigManager,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut holder = self.manager.turn_holder();
        *holder = None;
        self.manager
            .turn_validating
            .store(false, std::sync::atomic::Ordering::SeqCst);
        drop(holder);
        self.manager.turn_released.notify_all();
    }
}

/// Marks the turn holder as running key validators; dropping it clears the
/// mark, also when a validator panics.
struct Validating<'a> {
    manager: &'a ConfigManager,
}

impl Drop for Validating<'_> {
    fn drop(&mut self) {
        let holder = self.manager.turn_holder();
        self.manager
            .turn_validating
            .store(false, std::sync::atomic::Ordering::SeqCst);
        drop(holder);
        self.manager.turn_released.notify_all();
    }
}

/// Rejects non-finite floats, then runs the key's conversion and validator.
fn check_value(entry: &KeyEntry, value: &ConfigValue) -> Result<(), ValidationKind> {
    value
        .check_finite()
        .map_err(ValidationKind::from_value_error)?;
    entry.validate(value)
}

/// The verdict on one provider value: `Ok(None)` accepts the typed value,
/// `Ok(Some(text))` accepts its original text instead, `Err` rejects both.
type Verdict = Result<Option<ConfigValue>, ValidationKind>;

/// Checks a provider value: the typed value first, then, when the key rejects
/// its type and the provider kept the original text, that text as a `String`.
///
/// A key that accepts the typed value keeps it; a `String` key gets `007`
/// rather than failing on `Int(7)`. Only a
/// [`ValidationKind::TypeMismatch`] falls back to the text: an `OutOfRange`,
/// `NonFinite` or `Rejected` verdict stands, so an `f64` key fed
/// `9007199254740993` is not rounded through a lenient text parse. When both
/// fail, the typed value's reason is reported.
fn check_loaded(entry: &KeyEntry, loaded: &LoadedValue) -> Verdict {
    let typed = match check_value(entry, &loaded.value) {
        Ok(()) => return Ok(None),
        Err(kind) => kind,
    };
    if !matches!(typed, ValidationKind::TypeMismatch { .. }) {
        return Err(typed);
    }
    match &loaded.text {
        Some(text) => {
            let text = ConfigValue::String(text.clone());
            match check_value(entry, &text) {
                Ok(()) => Ok(Some(text)),
                Err(_) => Err(typed),
            }
        }
        None => Err(typed),
    }
}

/// Bit-exact equality of two values, so a `NaN` equals itself.
///
/// The derived `PartialEq` treats `NaN != NaN`, which would make the
/// re-check in [`ConfigManager::register`] see a change that never happened.
fn same_value(a: &ConfigValue, b: &ConfigValue) -> bool {
    match (a, b) {
        (ConfigValue::Float(x), ConfigValue::Float(y)) => x.to_bits() == y.to_bits(),
        (ConfigValue::FloatList(x), ConfigValue::FloatList(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits())
        }
        _ => a == b,
    }
}

/// Whether two snapshots of a key's raw provider layers are identical.
fn same_layers(
    a: Option<&Vec<(String, LoadedValue)>>,
    b: Option<&Vec<(String, LoadedValue)>>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.len() == y.len()
                && x.iter().zip(y).all(|((n, v), (m, w))| {
                    n == m && v.text == w.text && same_value(&v.value, &w.value)
                })
        }
        _ => false,
    }
}

fn validation(entry: &KeyEntry, kind: ValidationKind) -> ConfigError {
    ConfigError::Validation {
        key: entry.name.clone(),
        kind,
    }
}

/// Converts a value to `T` once and runs the key's check on the result;
/// shared by the sync and live reads.
fn convert<T: FromConfigValue>(key: &ConfigKey<T>, value: &ConfigValue) -> Result<T, ConfigError> {
    key.convert(value)
        .map_err(|kind| validation(key.entry(), kind))
}

fn existing(slot: &Slot, entry: &KeyEntry) -> Result<(), ConfigError> {
    if slot.entry.id == entry.id {
        Ok(())
    } else {
        Err(ConfigError::Registration {
            key: entry.name.clone(),
        })
    }
}

fn emit(handler: Option<&WarningHandler>, warnings: &[ValidationWarning]) {
    if let Some(handler) = handler {
        for warning in warnings {
            handler(warning);
        }
    }
}

/// The typed, layered configuration store.
///
/// All methods take `&self`; the state sits behind one [`RwLock`], so every
/// access, including a typed read, takes that lock. Reads share it and are
/// short, which is enough for configuration; a caller that reads a key on a
/// hot path can read it once and keep the typed value. See the
/// [module documentation](self) for the precedence and locking rules.
///
/// `Debug` prints key names and counts, never a value.
///
/// # Examples
///
/// ```
/// use pawells_config::key::ConfigKey;
/// use pawells_config::manager::ConfigManager;
///
/// let name = ConfigKey::<String>::builder("APP_NAME")
///     .default_value("demo".to_owned())
///     .build()?;
/// let manager = ConfigManager::new();
/// manager.register(&name)?;
/// assert_eq!(manager.list_registered_keys(), ["APP_NAME"]);
/// # Ok::<(), pawells_config::error::ConfigError>(())
/// ```
pub struct ConfigManager {
    state: RwLock<State>,
    /// The thread holding the mutation turn, if any; see [`OPTIMISTIC_ATTEMPTS`].
    turn: Mutex<Option<ThreadId>>,
    turn_released: Condvar,
    /// Whether the turn holder is running key validators; callers do not wait
    /// for the turn meanwhile. Written under the `turn` mutex.
    turn_validating: AtomicBool,
    /// Operation counters read by [`ConfigManager::stats`].
    counters: Counters,
}

impl fmt::Debug for ConfigManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.read();
        f.debug_struct("ConfigManager")
            .field("keys", &state.order)
            .field("namespaces", &state.namespaces.len())
            .field("defaults", &state.defaults.len())
            .field("provided", &state.provided.len())
            .field("overrides", &state.overrides.len())
            .field("pending_raw", &state.raw.len())
            .field("live", &state.live.len())
            .field("strict", &state.strict)
            .finish_non_exhaustive()
    }
}

impl Default for ConfigManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigManager {
    /// Creates an empty manager. Usable in a `static`.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::manager::ConfigManager;
    ///
    /// static MANAGER: ConfigManager = ConfigManager::new();
    /// assert!(MANAGER.list_registered_keys().is_empty());
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: RwLock::new(State::new()),
            turn: Mutex::new(None),
            turn_released: Condvar::new(),
            turn_validating: AtomicBool::new(false),
            counters: Counters::new(),
        }
    }

    /// Returns a snapshot of the operation counters.
    ///
    /// Reads, writes, registrations and provider loads are counted by outcome
    /// and failures by [`ConfigError::kind`](crate::error::ConfigError::kind).
    /// The snapshot holds no key name, provider name or value. Counters only
    /// grow; [`ConfigManager::reset`] keeps them.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// manager.get(&key)?;
    /// let stats = manager.stats();
    /// assert_eq!(stats.registrations.ok, 1);
    /// assert_eq!(stats.reads.ok, 1);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn stats(&self) -> ConfigStats {
        self.counters.snapshot()
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn turn_holder(&self) -> MutexGuard<'_, Option<ThreadId>> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Paces one attempt of an optimistic mutation loop.
    ///
    /// Below [`OPTIMISTIC_ATTEMPTS`] it waits while another thread holds the
    /// mutation turn; from then on it takes the turn and keeps it in `held`
    /// until the call returns. A call made from inside a validator, on any
    /// thread and of any key, never waits and never takes the turn
    /// ([`in_validator`]), so a validator that holds a lock of its own while
    /// calling back cannot deadlock against the turn holder. A caller also
    /// stops waiting while the holder runs a validator of its own
    /// ([`ConfigManager::validating`]): that validator may wait for this very
    /// call to return.
    fn pace<'a>(&'a self, attempt: usize, held: &mut Option<Turn<'a>>) {
        if held.is_some() || in_validator() {
            return;
        }
        let me = thread::current().id();
        let mut holder = self.turn_holder();
        while holder.is_some_and(|id| id != me)
            && !self
                .turn_validating
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            holder = self
                .turn_released
                .wait(holder)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if attempt >= OPTIMISTIC_ATTEMPTS && holder.is_none() {
            *holder = Some(me);
            *held = Some(Turn { manager: self });
        }
    }

    /// Marks the turn as validating while `held` owns it, so that other
    /// callers of [`ConfigManager::pace`] do not wait for it. Returns `None`
    /// when this call does not hold the turn.
    fn validating<'a>(&'a self, held: Option<&Turn<'a>>) -> Option<Validating<'a>> {
        held?;
        let holder = self.turn_holder();
        self.turn_validating
            .store(true, std::sync::atomic::Ordering::SeqCst);
        drop(holder);
        self.turn_released.notify_all();
        Some(Validating { manager: self })
    }

    /// Registers a key.
    ///
    /// The default is validated (non-finite floats are rejected) and stored in
    /// the DEFAULT tier. A provider value already loaded for the name is
    /// validated against the key and promoted into the provider tier; one that
    /// fails is skipped and reported to the warning handler (or, in strict mode,
    /// fails the call with [`ConfigError::ProviderValue`] and registers nothing;
    /// see [`ConfigManager::set_strict`]).
    /// A non-finite provider float (`NaN` or infinite) fails validation like
    /// any other invalid value: it is skipped and reported, and `register`
    /// still returns.
    ///
    /// Registering the same key again (same [`KeyId`]) is a no-op that keeps the
    /// original default.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Registration`] if the name is registered under another
    /// [`KeyId`], or the key's section prefix is already bound to a different
    /// section; [`ConfigError::Validation`] if the default is invalid;
    /// [`ConfigError::ProviderValue`] in strict mode if a pending provider
    /// value is rejected (the key stays unregistered).
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let a = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let b = ConfigKey::<u16>::builder("PORT").default_value(81).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&a)?;
    /// manager.register(&a.clone())?;
    /// assert!(manager.register(&b).is_err());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn register<T>(&self, key: &ConfigKey<T>) -> Result<(), ConfigError> {
        let result = self.register_entry(key);
        self.counters.record(Op::Register, &result);
        result
    }

    fn register_entry<T>(&self, key: &ConfigKey<T>) -> Result<(), ConfigError> {
        let entry = key.entry();
        let mut default_checked = false;
        let mut turn = None;
        let mut attempt = 0;
        let (handler, warnings) = loop {
            self.pace(attempt, &mut turn);
            attempt += 1;
            let layers = {
                let state = self.read();
                if let Some(slot) = state.keys.get(&entry.name) {
                    return existing(slot, entry);
                }
                state.raw.get(&entry.name).cloned()
            };
            let validating = self.validating(turn.as_ref());
            if !default_checked {
                if let Some(default) = &entry.default {
                    check_value(entry, default).map_err(|kind| validation(entry, kind))?;
                }
                default_checked = true;
            }
            let verdicts: Vec<Verdict> = layers
                .iter()
                .flatten()
                .map(|(_, loaded)| check_loaded(entry, loaded))
                .collect();
            drop(validating);

            let mut state = self.write();
            if let Some(slot) = state.keys.get(&entry.name) {
                return existing(slot, entry);
            }
            if same_layers(state.raw.get(&entry.name), layers.as_ref()) {
                let warnings = state.insert_key(entry, layers.as_ref(), verdicts)?;
                break (state.handler.clone(), warnings);
            }
        };
        drop(turn);
        self.counters.add_warnings(warnings.len());
        emit(handler.as_ref(), &warnings);
        Ok(())
    }

    /// Binds a key-name prefix to a section name for [`ConfigManager::save`].
    ///
    /// The section name is stored upper-cased. When prefixes overlap, the
    /// longest matching prefix wins regardless of registration order. The split
    /// is computed when a key is registered, so a namespace affects only keys
    /// registered after it. Registering a key made with
    /// [`Section::key`](crate::key::Section::key) does this automatically.
    ///
    /// # Errors
    ///
    /// [`ConfigError::InvalidKey`] for a name or prefix that is not a valid key
    /// name (empty, or containing `=`, `#`, whitespace or a control character);
    /// [`ConfigError::Registration`] if the prefix is already bound to a
    /// different section.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let manager = ConfigManager::new();
    /// manager.register_namespace("database", "DATABASE_")?;
    /// manager.register_namespace("DATABASE", "DATABASE_")?;
    /// assert!(manager.register_namespace("other", "DATABASE_").is_err());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn register_namespace(&self, name: &str, prefix: &str) -> Result<(), ConfigError> {
        for text in [name, prefix] {
            if !is_valid_name(text) {
                return Err(ConfigError::InvalidKey {
                    key: text.to_owned(),
                });
            }
        }
        let section = name.to_uppercase();
        let mut state = self.write();
        match state.namespaces.get(prefix) {
            Some(bound) if *bound != section => Err(ConfigError::Registration {
                key: prefix.to_owned(),
            }),
            Some(_) => Ok(()),
            None => {
                state.namespaces.insert(prefix.to_owned(), section);
                Ok(())
            }
        }
    }

    /// Sets the override value of a registered key.
    ///
    /// # Errors
    ///
    /// See [`ConfigManager::set_in`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let level = ConfigKey::<String>::builder("LEVEL").build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&level)?;
    /// manager.set(&level, "debug".to_owned())?;
    /// assert_eq!(manager.get(&level)?, "debug");
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn set<T: IntoConfigValue>(&self, key: &ConfigKey<T>, value: T) -> Result<(), ConfigError> {
        self.set_in(key, value, Tier::Override)
    }

    /// Sets a registered key's value in one tier.
    ///
    /// `Tier::Default` is the only way to rewrite the default tier after
    /// registration.
    ///
    /// # Errors
    ///
    /// [`ConfigError::NotRegistered`], [`ConfigError::Registration`] (the name
    /// is registered under another [`KeyId`]) or [`ConfigError::Validation`]
    /// (including `NonFinite` for `NaN` and infinities).
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::{ConfigManager, Tier};
    ///
    /// let ratio = ConfigKey::<f64>::builder("RATIO").default_value(0.5).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&ratio)?;
    /// manager.set_in(&ratio, 0.75, Tier::Default)?;
    /// assert_eq!(manager.get(&ratio)?, 0.75);
    /// assert!(manager.set_in(&ratio, f64::NAN, Tier::Override).is_err());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn set_in<T: IntoConfigValue>(
        &self,
        key: &ConfigKey<T>,
        value: T,
        tier: Tier,
    ) -> Result<(), ConfigError> {
        let result = self.set_checked(key, value, tier);
        self.counters.record(Op::Write, &result);
        result
    }

    fn set_checked<T: IntoConfigValue>(
        &self,
        key: &ConfigKey<T>,
        value: T,
        tier: Tier,
    ) -> Result<(), ConfigError> {
        let entry = key.entry();
        self.read().slot_for(&entry.name, entry.id)?;
        self.commit(entry, value.into_config_value(), tier, false)
            .map(drop)
    }

    /// Validates an encoded value and stores it in one tier.
    ///
    /// With `live`, the key's live provider is read in the same write-lock
    /// section and returned with a copy of the stored value (the value is
    /// cloned only when there is a provider).
    fn commit(
        &self,
        entry: &KeyEntry,
        encoded: ConfigValue,
        tier: Tier,
        live: bool,
    ) -> Result<Option<WriteThrough>, ConfigError> {
        check_value(entry, &encoded).map_err(|kind| validation(entry, kind))?;
        let mut state = self.write();
        state.slot_for(&entry.name, entry.id)?;
        let provider = if live {
            state
                .live
                .get(&entry.name)
                .map(|provider| (Arc::clone(provider), encoded.clone()))
        } else {
            None
        };
        state.tier_mut(tier).insert(entry.name.clone(), encoded);
        Ok(provider)
    }

    /// Reads the resolved value (override, else provider, else default).
    ///
    /// The value is converted to `T` and validated again.
    ///
    /// # Errors
    ///
    /// In check order: [`ConfigError::NotRegistered`],
    /// [`ConfigError::Registration`] (foreign [`KeyId`]), [`ConfigError::NotSet`],
    /// [`ConfigError::Validation`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let key = ConfigKey::<bool>::builder("FLAG").build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// assert!(manager.get(&key).is_err());
    /// manager.set(&key, true)?;
    /// assert!(manager.get(&key)?);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn get<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError> {
        self.typed(key, None)
    }

    /// Reads the value of a single tier only.
    ///
    /// # Errors
    ///
    /// As [`ConfigManager::get`]; [`ConfigError::NotSet`] if the tier holds no value.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::{ConfigManager, Tier};
    ///
    /// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// assert_eq!(manager.get_from(&key, Tier::Default)?, 80);
    /// assert!(manager.get_from(&key, Tier::Override).is_err());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn get_from<T: FromConfigValue>(
        &self,
        key: &ConfigKey<T>,
        tier: Tier,
    ) -> Result<T, ConfigError> {
        self.typed(key, Some(tier))
    }

    /// Reads the value the registered providers layered for `key`, ignoring
    /// the DEFAULT and OVERRIDE tiers.
    ///
    /// The provider tier is not a [`Tier`] because it cannot be written
    /// directly; this is its read-only accessor.
    ///
    /// # Errors
    ///
    /// As [`ConfigManager::get`]; [`ConfigError::NotSet`] if no provider
    /// supplied a value for the key.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// assert!(manager.get_provided(&key).is_err());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn get_provided<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError> {
        let result = self.provided_value(key);
        self.counters.record(Op::Read, &result);
        result
    }

    /// Reports which tier or provider supplies the resolved value of `key`.
    ///
    /// The answer follows the precedence of [`ConfigManager::get`]: an
    /// override wins, then the provider tier (named by the provider that
    /// supplied the winning value), then the default. The value is never
    /// exposed. It returns `None` when the key is not registered (or is
    /// registered under another [`KeyId`]) or has no value in any tier.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::{ConfigManager, Source};
    ///
    /// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// assert_eq!(manager.source_of(&key), Some(Source::Default));
    /// manager.set(&key, 8080)?;
    /// assert_eq!(manager.source_of(&key), Some(Source::Override));
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn source_of<T>(&self, key: &ConfigKey<T>) -> Option<Source> {
        let wanted = key.entry();
        let state = self.read();
        state.slot_for(&wanted.name, wanted.id).ok()?;
        if state.overrides.contains_key(&wanted.name) {
            Some(Source::Override)
        } else if state.provided.contains_key(&wanted.name) {
            state
                .provided_by
                .get(&wanted.name)
                .map(|name| Source::Provider(name.clone()))
        } else if state.defaults.contains_key(&wanted.name) {
            Some(Source::Default)
        } else {
            None
        }
    }

    fn provided_value<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError> {
        let wanted = key.entry();
        let value = {
            let state = self.read();
            state.slot_for(&wanted.name, wanted.id)?;
            state
                .provided
                .get(&wanted.name)
                .cloned()
                .ok_or_else(|| ConfigError::NotSet {
                    key: wanted.name.clone(),
                })?
        };
        convert(key, &value)
    }

    /// The typed read: the value is cloned out of the lock, then converted
    /// once with no lock held (the conversion and the check are user code).
    fn typed<T: FromConfigValue>(
        &self,
        key: &ConfigKey<T>,
        tier: Option<Tier>,
    ) -> Result<T, ConfigError> {
        let result = self.typed_value(key, tier);
        self.counters.record(Op::Read, &result);
        result
    }

    fn typed_value<T: FromConfigValue>(
        &self,
        key: &ConfigKey<T>,
        tier: Option<Tier>,
    ) -> Result<T, ConfigError> {
        let wanted = key.entry();
        let value = {
            let state = self.read();
            let (_, value) = state.lookup(&wanted.name, Some(wanted.id), tier)?;
            value.clone()
        };
        convert(key, &value)
    }

    /// Clones the entry and the value out of the lock.
    fn fetch(
        &self,
        name: &str,
        id: Option<KeyId>,
        tier: Option<Tier>,
    ) -> Result<(Arc<KeyEntry>, ConfigValue), ConfigError> {
        let state = self.read();
        let (slot, value) = state.lookup(name, id, tier)?;
        Ok((Arc::clone(&slot.entry), value.clone()))
    }

    /// Reads the resolved value of a registered key by name, untyped.
    ///
    /// The value is validated again. The result is the raw value, including for
    /// secret keys; use [`ConfigManager::redact`] for display.
    ///
    /// # Errors
    ///
    /// [`ConfigError::NotRegistered`], [`ConfigError::NotSet`] or
    /// [`ConfigError::Validation`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let key = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&key)?;
    /// assert_eq!(manager.get_value("PORT")?, ConfigValue::Int(80));
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn get_value(&self, name: &str) -> Result<ConfigValue, ConfigError> {
        let result = self.checked_value(name);
        self.counters.record(Op::Read, &result);
        result
    }

    fn checked_value(&self, name: &str) -> Result<ConfigValue, ConfigError> {
        let (entry, value) = self.fetch(name, None, None)?;
        check_value(&entry, &value).map_err(|kind| validation(&entry, kind))?;
        Ok(value)
    }

    /// Reads the resolved value as a non-empty string.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Required`] when the key is unset, `Null` or `""` (a
    /// whitespace-only string is returned unchanged);
    /// [`ConfigError::Validation`] when the value is not a string, carrying
    /// type names only; [`ConfigError::NotRegistered`] for an unknown name.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::error::ConfigError;
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let url = ConfigKey::<String>::builder("DATABASE_URL").build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&url)?;
    /// let err = manager.get_required("DATABASE_URL").unwrap_err();
    /// assert_eq!(err.to_string(), "Missing required configuration value: DATABASE_URL");
    /// manager.set(&url, "db://host".to_owned())?;
    /// assert_eq!(manager.get_required("DATABASE_URL")?, "db://host");
    /// # Ok::<(), ConfigError>(())
    /// ```
    pub fn get_required(&self, name: &str) -> Result<String, ConfigError> {
        let required = || ConfigError::Required {
            key: name.to_owned(),
        };
        match self.get_value(name) {
            Err(ConfigError::NotSet { .. }) => Err(required()),
            Err(err) => Err(err),
            Ok(ConfigValue::Null) => Err(required()),
            Ok(ConfigValue::String(text)) if text.is_empty() => Err(required()),
            Ok(ConfigValue::String(text)) => Ok(text),
            Ok(other) => Err(ConfigError::Validation {
                key: name.to_owned(),
                kind: ValidationKind::TypeMismatch {
                    expected: "string",
                    found: other.type_name(),
                },
            }),
        }
    }

    /// Lists registered key names in registration order.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let manager = ConfigManager::new();
    /// for name in ["B", "A"] {
    ///     manager.register(&ConfigKey::<String>::builder(name).build()?)?;
    /// }
    /// assert_eq!(manager.list_registered_keys(), ["B", "A"]);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    #[must_use]
    pub fn list_registered_keys(&self) -> Vec<String> {
        self.read().order.clone()
    }

    /// Loads a provider and layers its values on top of earlier providers.
    ///
    /// Layering is per key and in call order: the last registered provider
    /// wins, and registering a provider again moves it to the top for the keys
    /// it supplies. For a registered key a value is applied only if it
    /// validates; otherwise it is skipped, the warning handler gets the key and
    /// the provider name (never the value), and the earlier layer stays in
    /// effect. Values for keys that are not registered yet are cached and
    /// applied, layer by layer, when the key is registered. Those cached layers
    /// are identified by [`ConfigProvider::name`], so two providers with the
    /// same name share one: give different sources different names. Cached
    /// values stay until the key is registered,
    /// [`ConfigManager::discard_unregistered`] or [`ConfigManager::reset`]. A
    /// failing load changes nothing.
    ///
    /// The values come from [`ConfigProvider::load_with_text`]. When a key
    /// rejects a typed value that carries its original text, the text is tried
    /// as a [`ConfigValue::String`], so a `String` key receives `007` or
    /// `123456` from an environment provider exactly as written.
    ///
    /// Registering a provider again (a reload) only adds and replaces: a key
    /// that the provider supplied on an earlier load but omits now keeps the
    /// value it has in the provider tier. There is no way to unregister a
    /// provider; use [`ConfigManager::reset`] and register again to drop
    /// stale values.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Provider`] if `load` fails; in strict mode,
    /// [`ConfigError::ProviderValue`] if a value for a registered key is
    /// rejected (nothing from this provider is applied).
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
    /// struct Fixed;
    ///
    /// impl ConfigProvider for Fixed {
    ///     fn name(&self) -> &str {
    ///         "fixed"
    ///     }
    ///
    ///     fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
    ///         Ok(BTreeMap::from([("PORT".to_owned(), ConfigValue::Int(9000))]))
    ///     }
    ///
    ///     fn save(&self, _: &[SaveEntry], _: SaveMode) -> Result<(), ProviderError> {
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// manager.register_provider(&Fixed)?;
    /// assert_eq!(manager.get(&port)?, 9000);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn register_provider(&self, provider: &dyn ConfigProvider) -> Result<(), ConfigError> {
        let result = self.load_provider(provider);
        self.counters.record(Op::ProviderLoad, &result);
        result
    }

    fn load_provider(&self, provider: &dyn ConfigProvider) -> Result<(), ConfigError> {
        let loaded = provider.load_with_text()?;
        let provider_name = provider.name();
        let mut turn = None;
        let mut attempt = 0;
        let (mut state, verdicts) = loop {
            self.pace(attempt, &mut turn);
            attempt += 1;
            // The registered entry of each loaded key, aligned with `loaded`.
            let entries: Vec<Option<Arc<KeyEntry>>> = {
                let state = self.read();
                loaded
                    .keys()
                    .map(|key| state.keys.get(key).map(|slot| Arc::clone(&slot.entry)))
                    .collect()
            };
            // `None` for an unregistered key, else the validation result.
            let validating = self.validating(turn.as_ref());
            let verdicts: Vec<Option<Verdict>> = loaded
                .values()
                .zip(&entries)
                .map(|(loaded, entry)| entry.as_ref().map(|entry| check_loaded(entry, loaded)))
                .collect();
            drop(validating);

            let state = self.write();
            if state.same_entries(&loaded, &entries) {
                break (state, verdicts);
            }
        };
        let warnings = state.apply_provider(provider_name, loaded, verdicts)?;
        let handler = state.handler.clone();
        drop(state);
        drop(turn);
        self.counters.add_warnings(warnings.len());
        emit(handler.as_ref(), &warnings);
        Ok(())
    }

    /// Discards the provider values held for names no key is registered for,
    /// and returns how many names were discarded.
    ///
    /// [`ConfigManager::register_provider`] keeps every loaded value whose key
    /// is not registered yet, so a key registered later still gets it; with an
    /// unfiltered environment provider that is every process variable. Call
    /// this once every key is registered to drop those values. A key
    /// registered afterwards does not see them and keeps its default until
    /// a provider is registered again. Registered keys and their provider
    /// values are not affected.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::memory::MemoryProvider;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// let provider = MemoryProvider::new("mem")
    ///     .with("PORT", ConfigValue::Int(8080))
    ///     .with("UNRELATED", ConfigValue::String("kept until discarded".to_owned()));
    /// manager.register_provider(&provider)?;
    /// assert_eq!(manager.discard_unregistered(), 1);
    /// assert_eq!(manager.get(&port)?, 8080);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn discard_unregistered(&self) -> usize {
        let previous = std::mem::take(&mut self.write().raw);
        let count = previous.len();
        drop(previous);
        count
    }

    /// Sets or clears the handler called when lenient validation skips a provider value.
    ///
    /// The handler runs with no lock held and receives the key and provider
    /// name only.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::provider::ValidationWarning;
    ///
    /// let manager = ConfigManager::new();
    /// manager.set_validation_warning_handler(Some(Box::new(|warning: &ValidationWarning| {
    ///     eprintln!("skipped {} from {}", warning.key, warning.provider);
    /// })));
    /// manager.set_validation_warning_handler(None);
    /// ```
    pub fn set_validation_warning_handler(&self, handler: Option<BoxedWarningHandler>) {
        let previous = {
            let mut state = self.write();
            std::mem::replace(&mut state.handler, handler.map(Arc::from))
        };
        drop(previous);
    }

    /// Turns strict provider validation on or off (on by default).
    ///
    /// Lenient: a provider value that fails the key's finite
    /// check, conversion or validator is skipped and reported to the warning
    /// handler. Strict (the default): [`ConfigManager::register_provider`] and
    /// [`ConfigManager::register`] return [`ConfigError::ProviderValue`]
    /// instead, naming the key, the provider and why, never the value. A failing
    /// call changes nothing and emits no warning. Wrong types, out-of-range
    /// numbers, non-numeric text, lists, `Null` for a non-optional key and
    /// validator rejections are all covered.
    ///
    /// The flag applies to calls made after it is set. A value for a key that
    /// is not registered yet cannot be checked until the key is registered, so
    /// it fails `register` then; its raw layer stays recorded. `reset` turns the
    /// flag back on.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::error::ConfigError;
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    /// use pawells_config::memory::MemoryProvider;
    /// use pawells_config::value::ConfigValue;
    ///
    /// let port = ConfigKey::<u16>::builder("PORT").default_value(80).build()?;
    /// let manager = ConfigManager::new();
    /// manager.register(&port)?;
    /// let provider = MemoryProvider::new("mem").with("PORT", ConfigValue::Int(70_000));
    /// assert!(matches!(
    ///     manager.register_provider(&provider),
    ///     Err(ConfigError::ProviderValue { .. })
    /// ));
    /// assert_eq!(manager.get(&port)?, 80);
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn set_strict(&self, strict: bool) {
        self.write().strict = strict;
    }

    /// Whether strict provider validation is on; see [`ConfigManager::set_strict`].
    #[must_use]
    pub fn is_strict(&self) -> bool {
        self.read().strict
    }

    /// Clears every key, tier, cached value, namespace, live-read opt-in, the
    /// warning handler, and restores strict mode.
    ///
    /// Intended for tests. Anyone holding a reference to the manager can call
    /// it, which matters for the process-wide manager of the `global` feature.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::key::ConfigKey;
    /// use pawells_config::manager::ConfigManager;
    ///
    /// let manager = ConfigManager::new();
    /// manager.register(&ConfigKey::<String>::builder("A").build()?)?;
    /// manager.reset();
    /// assert!(manager.list_registered_keys().is_empty());
    /// # Ok::<(), pawells_config::error::ConfigError>(())
    /// ```
    pub fn reset(&self) {
        let previous = {
            let mut state = self.write();
            std::mem::replace(&mut *state, State::new())
        };
        drop(previous);
    }
}

#[cfg(test)]
mod tests;

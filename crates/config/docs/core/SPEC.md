# Core specification

Values, keys, the manager, layering, strict validation, the global default and live reads. The `env` and `json` providers are specified in [env](../env/SPEC.md) and [json](../json/SPEC.md).

## Value model

```rust
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    Null,
    String(String),
    Int(i64),
    UInt(u64),      // only above i64::MAX; anything that fits i64 is always Int
    Float(f64),
    Bool(bool),
    StringList(Vec<String>),
    IntList(Vec<i64>),
    FloatList(Vec<f64>),
    BoolList(Vec<bool>),
}

impl ConfigValue {
    pub const fn type_name(&self) -> &'static str;   // "null", "string", "int", "uint", "float", "bool", "string list", "int list", "float list", "bool list"
    pub fn check_finite(&self) -> Result<(), ValueError>;
}

pub trait FromConfigValue: Sized {
    const TYPE_NAME: &'static str;
    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError>;
}
pub trait IntoConfigValue {
    fn into_config_value(self) -> ConfigValue;
}

#[non_exhaustive]
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ValueError {
    TypeMismatch { expected: &'static str, found: &'static str },
    OutOfRange { expected: &'static str },
    NonFinite,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LenientBool(pub bool);
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text(pub String);
```

- Floats held in a `ConfigValue` are finite by contract. `check_finite` returns `ValueError::NonFinite` for a `Float` or `FloatList` element that is `NaN` or infinite. `IntoConfigValue` is infallible, so `f64::NAN.into_config_value()` is `Float(NaN)`; the manager runs `check_finite` on every default and every `set` and rejects such a value with `ValidationKind::NonFinite`.
- An empty list is `StringList(vec![])`. `Vec<i64>`, `Vec<f64>` and `Vec<bool>` encode an empty vector as `StringList(vec![])`, and every list type reads `StringList(vec![])` as empty. A non-empty `StringList` is not an int, float or bool list.
- There is no date variant: a date is an RFC 3339 `String`. Objects and mixed lists are not representable.
- `ConfigValue` has no `serde` derive. A provider that needs a JSON form maps the variants itself.
- `ValueError` carries type names only, never the offending value.

### Conversions

`FromConfigValue` and `IntoConfigValue` are implemented for a closed set of types: `bool`, `String`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `usize`, `f64`, `LenientBool`, `Text`, `Vec<String>`, `Vec<i64>`, `Vec<f64>`, `Vec<bool>` and `Option<T>` (`Null` reads as `None` and `None` encodes as `Null`; any other value reads through `T`). `IntoConfigValue` is also implemented for `&str` (encodes as `String`). `f32`, `i128`, `u128`, `isize` and reading a borrowed `&str` are outside the set: read a wider type and narrow it, or implement the traits for a caller-owned type. `TYPE_NAME` is the `expected` name in the errors of each implementation (`"i8"`, `"string"`, `"float list"`, ...).

| Target | Accepts | Notes |
|---|---|---|
| `String` | `String` | strict; no scalar coercion |
| `bool` | `Bool`, the exact strings `"true"` and `"false"` | strict; `Int(1)`, `"1"`, `"TRUE"` are `TypeMismatch` |
| `LenientBool` | `Bool`, `Int(1)`, `Int(0)`, `"1"`, `"0"`, `"true"` and `"false"` in any case | not `yes`/`no`/`on`/`off`; encodes as `Bool` |
| `Text` | `String`, `Int`, `UInt`, finite `Float`, `Bool` | rendered canonically and lossy (`1e3` reads as `1000`); `Null` and lists are `TypeMismatch`; encodes as `String`. It cannot recover text that a provider typed on load (see [Secrets](#secrets)) |
| `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `usize` | `Int`, `UInt`; a `Float` with no fractional part; a string of an optional sign and ASCII digits | a fractional `Float` is `TypeMismatch`; a value that does not fit the target (including digit strings beyond `i128`) is `OutOfRange` |
| `f64` | `Int`, `UInt`, `Float`, a string that parses as `f64` | a `NaN`, infinite or overflowing (`"1e999"`) result is `NonFinite`; an `Int` or `UInt` that `f64` cannot hold exactly (beyond 2^53 in magnitude with non-zero low bits, such as `i64::MAX`) is `OutOfRange` instead of being rounded |
| `Vec<String>` | `StringList` | |
| `Vec<i64>` | `IntList`, empty `StringList` | |
| `Vec<f64>` | `FloatList` (finite), `IntList` (widened exactly; an element `f64` cannot hold exactly is `OutOfRange`), empty `StringList` | |
| `Vec<bool>` | `BoolList`, empty `StringList` | |

- Encoding `i8`, `i16`, `i32`, `i64`, `u8`, `u16` and `u32` gives `Int`. `u64` and `usize` encode as `Int` when the value fits `i64` and otherwise as `UInt`, so every `u64` round-trips exactly (`UInt` holds only values above `i64::MAX`, which keeps equality unambiguous). A `UInt` read as `i64` is `OutOfRange`. There is no unsigned list variant: a list holding such a value is not representable and falls back to `FloatList` where a provider parses one.
- `ConfigValue` conversions never include a value in an error.

## Keys and sections

```rust
pub struct ConfigKey<T> { /* erased entry behind an Arc; T is a marker */ }
impl<T> ConfigKey<T> {
    pub fn name(&self) -> &str;
    pub fn id(&self) -> KeyId;
    pub fn is_secret(&self) -> bool;
    pub fn description(&self) -> Option<&str>;
    pub fn section(&self) -> Option<&Section>;
}
impl<T: FromConfigValue + IntoConfigValue + 'static> ConfigKey<T> {
    pub fn builder(name: impl Into<String>) -> ConfigKeyBuilder<T>;
}

pub struct ConfigKeyBuilder<T> { /* ... */ }
impl<T: FromConfigValue + IntoConfigValue + 'static> ConfigKeyBuilder<T> {
    pub fn default_value(self, value: T) -> Self;
    pub fn validate(self, f: impl Fn(&T) -> Result<(), String> + Send + Sync + 'static) -> Self;
    pub fn secret(self) -> Self;
    pub fn description(self, text: impl Into<String>) -> Self;
    pub fn build(self) -> Result<ConfigKey<T>, ConfigError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(/* private */);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section { /* name, prefix */ }
impl Section {
    pub fn new(name: &str) -> Self;
    pub fn name(&self) -> &str;
    pub fn prefix(&self) -> &str;
    pub fn key<T: FromConfigValue + IntoConfigValue + 'static>(&self, field: &str) -> ConfigKeyBuilder<T>;
}
```

- `ConfigKey<T>` is `Send + Sync` and cheap to clone for every `T`. Its `Debug` output shows the name, id and secret flag, never the default.
- `default_value` encodes the default to its canonical `ConfigValue` immediately; the manager validates it at registration. A key without a default has no DEFAULT-tier value, and reading it yields `NotSet`.
- `validate` runs after conversion to `T`. Its `Err` message is kept in the resulting error (`ValidationKind::Rejected(Some(..))`) only for non-secret keys; for a secret key it is dropped (`Rejected(None)`).
- `build` returns `ConfigError::InvalidKey` for an empty name or a name containing `=`, `#`, whitespace or a control character. The TypeScript package applies the same rule (`testdata/vectors/key-names.json`).
- Identity: every `build` draws a fresh `KeyId` from a private atomic counter. `Clone` keeps the id. There is no public `KeyId` constructor. Define each key once, for example in a `LazyLock` static.
- `Section::new(name)` has prefix `name.to_uppercase() + "_"`. `Section::key::<T>(field)` starts a key named `<PREFIX><field>`, with the field kept as written: `Section::new("db").key::<String>("host")` is named `DB_host`. The field is validated like any key name when the key is built.
- Registering a key made with `Section::key` binds the upper-cased section name to the prefix (see `register_namespace`), unless the section name is empty. In `SaveEntry`, such a key has `section == "DB"` and `field == "host"`.

## Provider contract

```rust
pub trait ConfigProvider {
    fn name(&self) -> &str;
    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError>;
    fn load_with_text(&self) -> Result<BTreeMap<String, LoadedValue>, ProviderError> { /* load(), no text */ }
    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError>;
}

#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct LoadedValue {
    pub value: ConfigValue,
    pub text: Option<String>,             // the text `value` was typed from, when it differs
}
impl LoadedValue {
    pub const fn new(value: ConfigValue) -> Self;
    pub fn with_text(value: ConfigValue, text: impl Into<String>) -> Self;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SaveMode { Template, Snapshot }

#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct SaveEntry {
    pub key: String,
    pub section: String,              // "" for no section; then field == key
    pub field: String,
    pub value: Option<ConfigValue>,
    pub is_secret: bool,
    pub description: Option<String>,
}
impl SaveEntry {
    pub fn new(
        key: impl Into<String>,
        section: impl Into<String>,
        field: impl Into<String>,
        value: Option<ConfigValue>,
        is_secret: bool,
        description: Option<String>,
    ) -> Self;
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidationWarning { pub key: String, pub provider: String, pub kind: ValidationKind }
impl ValidationWarning {
    pub fn new(key: impl Into<String>, provider: impl Into<String>, kind: ValidationKind) -> Self;
}
```

- The trait is object-safe, synchronous and has no `Send` or `Sync` bound, so a provider that wraps a non-thread-safe host handle can implement it. The manager borrows a provider for one call and never stores it.
- `SaveMode::Template` writes the registered defaults; `SaveMode::Snapshot` writes the resolved values. In `Template` mode `ConfigManager::save` never hands a provider a secret value: an entry with `is_secret == true` arrives with `value: None`, whatever the key's default, so the guarantee does not depend on the provider. A provider renders a placeholder for such an entry from `is_secret` (`KEY=` in `.env`, `null` in JSON).
- `load_with_text` returns the values of `load`, each as a `LoadedValue` with the text it was typed from when a provider types text best-effort and the typed value does not reproduce that text (`EnvProvider`: `123456` as `Int`, `007` as `Int(7)`, `true`, `null`, `1.50`). The default implementation wraps `load` with `text: None`, which suits providers whose values are typed at the source (`MemoryProvider`, `JsonProvider`); an override must return the same values as `load`. `register_provider` calls it (see [Provider layering](#provider-layering)). `LoadedValue`'s `Debug` prints the value's type name and whether text is present, never a value or the text.
- `SaveEntry` is `#[non_exhaustive]` with public fields and is built with `SaveEntry::new` or, for fewer positional arguments, `SaveEntry::builder(key)` (`.section`, `.field`, `.value`, `.secret`, `.description`, `.build`; defaults: no section, field equal to the key, no value, not secret, no description). `SaveEntryBuilder`'s `Debug` redacts a secret value like `SaveEntry`'s. Its `Debug` output prints `<redacted>` instead of the value when `is_secret` is true. `SaveMode` is not `#[non_exhaustive]`; `ValidationWarning` is, and is built with `ValidationWarning::new`.
- A provider that persists to untrusted media must not write the value of an entry with `is_secret == true`.
- `ValidationWarning` names a key, a provider and the `ValidationKind` of the rejection, and never carries a value (a secret key's validator message is already dropped from the kind).
- Per-call output overrides are inherent methods of the file providers (`save_with`), not part of the trait.
- `ConfigProvider` covers load-time reads and saves only. The asynchronous per-key contract is the separate `LiveConfigProvider` (see [Live reads](#live-reads)).

## Manager

```rust
pub struct ConfigManager { /* RwLock<State> */ }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier { Default, Override }

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source { Default, Provider(String), Override }   // never carries a value

impl Default for ConfigManager { /* equals new() */ }

impl ConfigManager {
    pub const fn new() -> Self;
    pub fn register<T>(&self, key: &ConfigKey<T>) -> Result<(), ConfigError>;
    pub fn register_namespace(&self, name: &str, prefix: &str) -> Result<(), ConfigError>;
    pub fn set<T: IntoConfigValue>(&self, key: &ConfigKey<T>, value: T) -> Result<(), ConfigError>;
    pub fn set_in<T: IntoConfigValue>(&self, key: &ConfigKey<T>, value: T, tier: Tier) -> Result<(), ConfigError>;
    pub fn get<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError>;
    pub fn get_from<T: FromConfigValue>(&self, key: &ConfigKey<T>, tier: Tier) -> Result<T, ConfigError>;
    pub fn get_provided<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError>;   // the layered provider tier only; NotSet when no provider supplied the key
    pub fn source_of<T>(&self, key: &ConfigKey<T>) -> Option<Source>;   // which tier or provider supplies the resolved value; value-free
    pub fn get_value(&self, name: &str) -> Result<ConfigValue, ConfigError>;
    pub fn get_required(&self, name: &str) -> Result<String, ConfigError>;
    pub fn list_registered_keys(&self) -> Vec<String>;
    pub fn register_provider(&self, provider: &dyn ConfigProvider) -> Result<(), ConfigError>;
    pub fn discard_unregistered(&self) -> usize;
    pub fn set_validation_warning_handler(
        &self,
        handler: Option<Box<dyn Fn(&ValidationWarning) + Send + Sync>>,
    );
    pub fn save(&self, provider: &dyn ConfigProvider, mode: SaveMode) -> Result<(), ConfigError>;
    pub fn redact(&self) -> BTreeMap<String, ConfigValue>;
    pub fn redact_section(&self, name: &str) -> BTreeMap<String, ConfigValue>;
    pub fn is_secret(&self, name: &str) -> Option<bool>;
    pub fn set_strict(&self, strict: bool);   // default true; see Strict validation
    pub fn is_strict(&self) -> bool;
    pub fn reset(&self);
}
```

The live-read methods (`enable_live_reads`, `disable_live_reads`, `is_live_read_enabled`, `get_async`, `get_value_async`, `set_async`) are specified under [Live reads](#live-reads). The methods above never call a live provider.

### Tiers and resolution

- Precedence is DEFAULT < provider < OVERRIDE, resolved at read time from three maps; there is no resolved-value cache.
- The provider tier is filled only by `register_provider` and is read on its own with `get_provided`; it is not a `Tier` because it cannot be written directly. `Tier` names the two tiers that can be written or read on their own.
- `set` writes the OVERRIDE tier; `set_in(.., Tier::Default)` is the only way to rewrite the DEFAULT tier after registration.
- `get` resolves the value, runs the finite check and the key's conversion and validator again, and converts to `T`. `get_from(key, tier)` reads only that tier (`Default` or `Override`) and returns `NotSet` when the tier holds no value; providers do not contribute to it.
- Check order for typed access: registered (`NotRegistered`), same `KeyId` (`Registration`), value present (`NotSet`), then validation (`Validation`).

### Registration

- `register` validates the default (finite check, then conversion and validator) and stores the canonical encoded default in the DEFAULT tier. It records the secret flag, description and save layout, then applies any raw provider values cached for the name (see [Provider layering](#provider-layering)).
- Registering the same key again (same `KeyId`, including a clone) is a no-op that keeps the current default. A different `KeyId` under the same name is `ConfigError::Registration`, even when the descriptors are structurally equal. Typed `get`, `get_from`, `set` and `set_in` on a name registered under another `KeyId` are also `Registration`, which prevents reading a value as the wrong `T`. `get_value` and `get_required` take a name and do not check identity.
- `register` is `Registration` too when the key's section prefix is already bound to a different section. An invalid default is `Validation` and leaves the key unregistered.
- `register_namespace(name, prefix)` binds a key-name prefix to a section name for `save`. The section name is stored upper-cased. A `name` or `prefix` that is not a valid key name (empty, or containing `=`, `#`, whitespace or a control character) is `InvalidKey`; a prefix already bound to a different (upper-cased) section is `Registration`; repeating the same binding is a no-op. When prefixes overlap, the longest matching prefix that leaves a non-empty field wins, regardless of registration order. The split is computed when a key is registered, so a namespace affects only keys registered after it. A key that matches no prefix has `section == ""` and `field == key`.

### Reading

- `get_value(name)` returns the resolved raw `ConfigValue` after validating it, including for secret keys; use `redact` for display. Errors: `NotRegistered`, `NotSet`, `Validation`.
- `get_required(name)` returns the resolved value as a `String`. Unset, `Null` and `""` are `ConfigError::Required`; a whitespace-only string is returned unchanged; a value that is not a string is `Validation` with `ValidationKind::TypeMismatch { expected: "string", found }`; an unknown name is `NotRegistered`.
- `list_registered_keys` returns key names in registration order.
- `source_of(key)` reports where the resolved value of `key` comes from, following the precedence of `get`: `Source::Override` when the OVERRIDE tier holds a value, else `Source::Provider(name)` with the `provider.name()` of the provider whose value won (the last registered provider that supplied a valid value, also when the key was registered after the provider), else `Source::Default` when the key has a default. It is `None` when the key is not registered under this `KeyId` or no tier holds a value. It never exposes a value. `reset` clears the attribution with the tiers.

### Saving and redaction

- `save` builds one `SaveEntry` per registered key in registration order and calls `provider.save`. `Template` reads the DEFAULT tier, except that a secret key always has `value: None` (its default never reaches the provider); `Snapshot` reads the resolved value, secret or not. A key without a value has `value: None`. `is_secret` and `description` come from the key. In `Snapshot` mode every present value is validated first, and a failure aborts the save with `Validation` before the provider is called. A provider failure is `ConfigError::Provider`.
- `redact` returns the resolved values of registered keys that have a value (unset keys are omitted). A secret key maps to `String("***")`; a value that fails validation maps to `String("<invalid>")`. A lookup that finds no key metadata is treated as secret.
- `redact_section(name)` is `redact` limited to one section. The name is matched case-insensitively against the upper-cased section names recorded for `save`; an unknown section gives an empty map and an empty name selects the keys that have no section. Keys are reported by their full names.
- `is_secret(name)` returns `Some(flag)` for a registered key and `None` for an unknown name. The flag is the key's `secret()` setting, independent of the value: a secret key is `Some(true)` set or unset, with or without a default, and a plain key whose value is `"***"` is `Some(false)`. It exposes no value.
- `Debug` for `ConfigManager` prints key names and counts (including the count of live-read keys), never a value.

### Warnings and reset

- `set_validation_warning_handler(Some(handler))` installs the handler called with each `ValidationWarning` (key, provider and the `ValidationKind` of the rejection); `None` clears it. The handler runs with no lock held.
- `reset` clears every key, tier, cached raw value, namespace and live-read opt-in, the warning handler and strict mode.
- `discard_unregistered()` drops every cached raw value (see [Provider layering](#provider-layering)) and returns the number of key names dropped. Registered keys, their tiers and every other setting are unchanged. A key registered afterwards sees no value from the providers registered before the call.

### Concurrency

- All methods take `&self` over a `std::sync::RwLock`. The manager owns only data and `Arc<dyn Fn + Send + Sync>` validators, so it is `Send + Sync` on every target and usable in a `static` (`new` is a `const fn`). Every access, a typed read included, takes that one lock; reads share it and are short, and a caller that reads a key on a hot path can read it once and keep the typed value.
- Validators and conversions run with no lock held (the entry is an `Arc` cloned out of the read lock), so a validator may call back into the manager. Each mutation computes its result first and commits it in one short write-lock section, re-checking the state it read and retrying if it changed. `register` and `register_provider` retry optimistically at most 8 times; from then on the call holds the manager's mutation turn, so every other top-level `register` and `register_provider` call (on another thread) waits until it returns, except while the holder runs a key validator. A call made from inside a key validator, on any thread, never waits for the turn, so a validator that holds a lock of its own while calling back cannot deadlock against the turn holder; such calls are the only ones that can still change what the holder read. The turn only paces callers and never blocks one while its holder runs key validators (the holder marks that phase, and a waiting call proceeds as an ordinary optimistic attempt), so a validator of the turn holder that blocks until another thread's top-level `register` or `register_provider` call returns (joining a thread it spawned, or waiting on a channel) cannot deadlock. The holder may then re-validate if that call changed what it read. A poisoned lock is recovered with `PoisonError::into_inner`.
- A typed read (`get`, `get_from`, `get_provided`, `get_async`) converts the value to `T` once and runs the key's validator on that `T`; the errors, their order and the secret redaction are those of the untyped validation.
- Ordering is deterministic: `BTreeMap` lookups plus a `Vec` of registration order. No `HashMap` is used.

## Provider layering

Any number of providers may be registered on one manager, from any crate. They layer in call order and the last registered provider that supplies a key wins for that key.

- `register_provider` calls `provider.load_with_text()` (which is `load()` for a provider that does not override it) and applies the result at once. A failing `load` returns `ConfigError::Provider` and changes nothing, so earlier layers keep resolving as before.
- Layering is per key: a provider that does not supply a key leaves an earlier provider's value in effect. There is no merge inside a value; a list or string is replaced, never combined.
- Layering happens inside the provider tier. DEFAULT < provider (layered) < OVERRIDE still holds, so `set` beats every provider and `get_from(key, Tier::Default)` is unaffected by providers.
- Call order decides, not provider name or type: registering `A, B, C` makes `C` win on shared keys, and `A, C, B` makes `B` win.
- For a registered key, a provider value that validates (finite check, conversion, validator) is stored in the provider tier. When the typed value fails with `ValidationKind::TypeMismatch` and the provider kept its original text (`LoadedValue::text`), that text is checked as `ConfigValue::String` and, if it validates, stored instead: a `String` key receives `123456`, `true`, `null`, `007` or `1.50` from `EnvProvider` exactly as written. A key that accepts the typed value keeps it, so typed keys (`i64`, `bool`, `Option<T>` for `null`, lists, `Text`) convert as before. An `OutOfRange`, `NonFinite` or `Rejected` verdict on the typed value is final and the text is not tried, so an `f64` key fed `9007199254740993` (or `u64::MAX`) is rejected with `OutOfRange` rather than rounded through a lenient parse of the text. When both fail, the typed value's `ValidationKind` is reported. The same rule applies when a raw layer is applied at `register`. By default a value that fails is an error (see [Strict validation](#strict-validation)). In lenient mode, `set_strict(false)`, it is skipped, the earlier layer's value stays in effect, and the warning handler receives a `ValidationWarning` with the key and the provider name (never the value).
- For a key that is not registered yet, the manager keeps one raw layer per provider name per key, in call order. When the key is registered, each layer is validated in order: valid layers are applied (the last valid one wins). An invalid layer makes `register` fail by default, and produces a warning in lenient mode. Layering is therefore identical whether keys are registered before or after providers, or between them.
- Cost of the raw cache: every loaded value whose name no key is registered for stays in the manager (with its original text) until that key is registered, `discard_unregistered` is called or the manager is reset; with feature `global` the manager lives for the whole process. An `EnvProvider` over `EnvSource::Process` without a filter loads the whole process environment, so unrelated credentials (cloud credentials, for example) would be retained. Filter it with `EnvProvider::with_prefix` or `with_allowed_keys`, and call `discard_unregistered` once every key is registered.
- A non-finite provider float (`NaN`, `+inf`, `-inf`, as a `Float` or inside a `FloatList`) is an invalid value like any other: it fails the finite check (`ValidationKind::NonFinite`). By default that is an error; in lenient mode it is skipped with a `ValidationWarning`. It never makes `register` or `register_provider` hang. `register` compares raw layers bit-exactly when it re-checks for concurrent changes, so a `NaN` layer equals itself.
- Registering a provider again only adds and replaces: a key that the provider does not supply on a later call keeps its provider-tier value, because the provider tier holds one value per key, not one per provider. There is no `unregister_provider`; `reset` and registering again is the way to drop stale values.
- Registering a provider again re-applies its `load` result and moves its layer to the top for the keys it supplies, for registered and unregistered keys alike. Layers are identified by `provider.name()`, so two providers with the same name share a layer: this is what makes registering the same provider again a reload. It has one visible consequence for a key registered after both providers: the later provider's raw value replaces the earlier one, so if that value then fails validation there is no earlier value to fall back to (with distinct names the manager would warn and fall back). Give providers that are different sources different names.
- The behaviour is independent of the provider: it is the same for `MemoryProvider`, `EnvProvider`, `JsonProvider` and any external `ConfigProvider`.

`tests/core_manager.rs` states the requirements with `MemoryProvider` only, so they run with no feature: three providers `A`, `B`, `C` with overlapping keys resolve by call order for `A, B, C` and `A, C, B`; the same holds with keys registered before, after and between providers; an invalid later value is skipped, reported to the handler, and the earlier layer resolves; an override beats all layers; registering `A` again after `C` makes `A` win; a failing `load` leaves earlier layers untouched; `NaN`, `+inf` and `-inf` provider floats are skipped with a warning and `register` returns. `tests/env.rs` adds a cross-provider case (`EnvProvider` over `MemoryProvider`).

## Strict validation

Per manager and on by default. `set_strict(false)` selects the lenient behaviour, where a provider value that fails validation is skipped and reported to the warning handler.

- `set_strict(true)` makes a provider value that fails the finite check, the key's conversion or its validator an error instead of a skipped value. `is_strict()` reads the flag. The flag applies to calls made after it is set; the global manager is configured through `global::manager().set_strict(..)`.
- `register_provider` returns `ConfigError::ProviderValue { key, provider, kind }` for the first rejected value of a registered key (in key order). The call is all or nothing: nothing from that provider is applied, no warning is emitted, and earlier layers keep resolving.
- A value for a key that is not registered yet cannot be checked (its type is unknown), so `register_provider` records its raw layer as before and `register` returns `ProviderValue` for the first invalid layer in call order. The key stays unregistered and the raw layers are kept.
- `kind` is a `ValidationKind`: `TypeMismatch` (wrong type, non-numeric text for a numeric key, a list or `Null` for a scalar key), `OutOfRange`, `NonFinite` or `Rejected` (a validator; the message is dropped for a secret key). `Null` is accepted only by `Option<T>` keys. The error carries only the key name, the provider name and the kind, never the value.
- A value accepted through its original text (see [Provider layering](#provider-layering)) is not a rejection, so a `String` key fed `123456` by `EnvProvider` does not fail with strict validation.
- The provider's own `load` failure is still `ConfigError::Provider`; `set`, `get` and the live reads are unaffected.
- Nothing platform-specific: it is the same on wasm32.

`tests/core_strict.rs` runs every case against both modes with `MemoryProvider` (bool, text, `u64`, `i64`, `u16`, `f64` and a validated enum-like string key; wrong type, out of range, non-numeric text, lists, `Null`, `NaN`/infinite floats, validator rejections), registration after the provider, all-or-nothing, `reset` and value-free errors; `tests/env.rs`, `tests/json.rs` and `tests/global.rs` add one case each.

## MemoryProvider

```rust
pub struct MemoryProvider { /* name, Mutex<State> */ }
impl MemoryProvider {
    pub fn new(name: impl Into<String>) -> Self;
    pub fn with(self, key: impl Into<String>, value: ConfigValue) -> Self;
    pub fn insert(&self, key: impl Into<String>, value: ConfigValue);
    pub fn value(&self, key: &str) -> Option<ConfigValue>;
    pub fn saved(&self) -> Vec<SaveEntry>;
    pub fn saved_mode(&self) -> Option<SaveMode>;
}
```

- `load` returns a clone of the stored map, sorted by key. `with` and `insert` replace an existing value for the key.
- `save` never fails and never changes the loaded values. It keeps only the entries and the mode of the most recent call; `saved` returns them in order (empty before any save) and `saved_mode` returns the mode (`None` before any save).
- It is `Send + Sync`; a poisoned lock is recovered. `Debug` prints the name and counts, never a value.
- It also implements `LiveConfigProvider` over the same store; see [Live reads](#live-reads). The inherent helpers are named `insert` and `value` so they never shadow the live `set` and `get`.

## Global default (feature `global`)

`pawells_config::global` holds `static DEFAULT: ConfigManager = ConfigManager::new();` and one function:

```rust
pub fn manager() -> &'static ConfigManager;
```

Every manager method is reached through `manager()` (`global::manager().register(&key)`, `global::manager().get(&key)`, ...); the module has no delegating free functions, so there is one path to each method.

Trust model: the global manager is shared by every crate linked into the process and has no access control. Any code can register keys and providers, `set` an override that beats every provider, install the warning handler, toggle strict mode or `reset` everything. It is trusted, process-wide state; keys whose integrity matters (credentials, security switches) belong in an owned `ConfigManager` that only the owning code can reach. Tests that use it need unique key names and, around `reset`, a lock that serialises them.

## Errors

All error enums are `#[non_exhaustive]`, derive `Debug`, `Clone`, `PartialEq`, `Eq` and `thiserror::Error`, and are `Send + Sync + 'static`. They carry key names, provider names and (for files) paths, never a configuration value.

```rust
#[non_exhaustive]
pub enum ConfigError {
    Registration { key: String },        // conflicting descriptor, namespace or foreign KeyId; shown in escaped (Debug) form
    NotRegistered { key: String },
    NotSet { key: String },
    Required { key: String },            // "Missing required configuration value: <key>"
    Validation { key: String, kind: ValidationKind },
    InvalidKey { key: String },          // shown in escaped (Debug) form
    ProviderValue { key: String, provider: String, kind: ValidationKind },   // strict validation only; "Provider <provider> supplied an invalid value for configuration key <key>: <kind>"
    Provider(ProviderError),             // #[from]
}

#[non_exhaustive]
pub enum ValidationKind {
    TypeMismatch { expected: &'static str, found: &'static str },
    OutOfRange,
    NonFinite,
    Rejected(Option<String>),
}
impl ValidationKind {
    pub fn rejected(message: String, secret: bool) -> Self;   // drops the message when secret
}

#[non_exhaustive]
pub enum ProviderError {
    Io { path: PathBuf, kind: std::io::ErrorKind },
    Backend { source_id: String, kind: std::io::ErrorKind },   // a non-file backend failed; source_id is an opaque instance id (shown escaped), never a path, value or backend text
    InvalidProviderName,                 // a provider name that is empty or whitespace-only; the name is not carried
    PathTraversal { path: PathBuf },
    SymlinkRejected { path: PathBuf },
    FileTooLarge { path: PathBuf, limit: u64 },
    NotFound { path: PathBuf },
    Parse { line: usize, column: usize },
    KeyCollision { key: String },        // shown in escaped (Debug) form
    InvalidKey { key: String },          // shown in escaped (Debug) form
    InvalidValue { key: String },        // a value the provider cannot represent (a line break in a `.env` value); key shown escaped
    InvalidFileMode { mode: u32 },       // bits above 0o7777
    SecretFile { variable: String, kind: std::io::ErrorKind },  // never the pointer value
    Serialization,
    Decryption,                          // fixed message "Failed to decrypt configuration value"; no key, value or ciphertext
    Unsupported { provider: &'static str },
}
```

- `ConfigError::Validation` displays as `Validation failed for configuration key <key>: <kind>`; `Rejected(Some(m))` displays as `rejected: <m>` and `Rejected(None)` as `rejected`.
- An `io::Error` is reduced to its `ErrorKind` and a JSON parse error to a line and column, so no error has a `source` that could embed a value.
- External provider crates may construct every `ProviderError` variant. A non-file medium reports failures as `Backend { source_id, kind }` and rejects an unusable provider name with `InvalidProviderName`; `Io.path` is for file paths only. Within `pawells-config`, only the credential configuration provider returns them.
- Every `Err` from a public method is one of these types.

## Secrets

- A key built with `secret()` is a secret key. Its validator message is dropped from errors (`Rejected(None)`), `redact` and `redact_section` show `String("***")`, and `SaveEntry::is_secret` is true.
- `SaveMode::Template` never writes a secret value: the manager passes a secret entry with `value: None`, and `EnvProvider` writes `KEY=` and `JsonProvider` writes `null` (both also blank a secret value handed to them directly). `SaveMode::Snapshot` passes the resolved value to the provider, and the file providers write it in clear text, owner-only (`0o600`) by default on unix; on Windows the mode is not applied and the file inherits the directory's ACLs.
- Best-effort typing can alter a secret: an `EnvProvider` value that looks like a JSON literal is typed on load. Through the manager a `String` key recovers the original text of a value typed to a number, boolean, `null` or list (`123456`, `007`, `1.50` and `true` arrive exactly as written, instead of being skipped with a warning and falling back to the default), but a quoted value is still a JSON string (`"x"` loses its quotes) and `Text` renders the typed value (`007` as `7`). Read secret keys as `String`, and load a provider that supplies secrets with `raw_strings()` when values may be quoted; values resolved from secret files are always untyped.
- `ConfigManager::get_value` and the typed getters return the raw value; redaction applies to `redact`, `redact_section`, errors and `Debug` output.
- Flagging a key secret is the caller's responsibility; keys are not secret by default.
- A provider cannot be forced to honour `is_secret`. A provider for untrusted media must not persist a secret value; a host-specific provider implements the public `ConfigProvider` trait in the crate that owns the host.
- A `ConfigValue` holds plain text and is not zeroized: every tier, cache and returned copy of a secret stays in memory until it is dropped and the allocator reuses it.

## Live reads

Live reads let a key opt in to being read from, and written through to, an asynchronous backend (for example a document database) on every call, instead of being resolved from the load-time tiers. They are additive: the synchronous `ConfigProvider`, `get`, `get_from`, `set`, `register_provider`, `save` and `redact` behave as specified above, with or without live reads.
### Representation

- Native `async fn` in a trait is not dyn-compatible, and the manager holds heterogeneous providers per key, so the live trait returns boxed futures.
- The crate has no async executor and wasm32 has no approved one, so the trait and the manager futures depend on `core::future::Future` and `core::pin::Pin` only. The crate does not use `futures-core`, `tokio`, `async-trait` or `wasm-bindgen-futures`.
- The public surface is identical on native and wasm32: there is no `cfg` on any signature, including the `Send` bounds.
- Returned futures are **not `Send`**. A `Send` future bound would force the same bound on wasm32, where host-handle-backed providers cannot meet it; a `cfg`-dependent bound would break the identical-surface rule. A future that is not `Send` runs on the current thread: with tokio use a current-thread runtime, a `LocalSet`, or `block_on` on a dedicated thread; `tokio::spawn` of a manager future does not compile on a multi-thread runtime.
- The trait requires `Send + Sync` of the provider object itself, because the manager stores `Arc<dyn LiveConfigProvider>` inside its `RwLock` and stays `Send + Sync` and `static`-capable. A wasm32 provider therefore must not own a non-`Send` host handle; like `WebStorageProvider` it acquires the handle inside each call.

### Provider contract (`pawells_config::live`, always compiled)

```rust
pub type LiveFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ProviderError>> + 'a>>;

pub trait LiveConfigProvider: Send + Sync {
    fn name(&self) -> &str;
    /// Reads the current stored value of `key`; `Ok(None)` means "no record".
    fn get<'a>(&'a self, key: &'a str) -> LiveFuture<'a, Option<ConfigValue>>;
    /// Writes one value. The default body returns `Err(ProviderError::Unsupported { provider: "live" })`.
    fn set<'a>(&'a self, write: LiveWrite<'a>) -> LiveFuture<'a, ()>;
}

#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct LiveWrite<'a> {
    pub key: &'a str,
    pub value: &'a ConfigValue,
    pub is_secret: bool,
}
impl<'a> LiveWrite<'a> {
    pub fn new(key: &'a str, value: &'a ConfigValue, is_secret: bool) -> Self;
}
```

- It is a separate trait, not a supertrait relationship with `ConfigProvider`: a type may implement either or both, and a live-only backend need not implement `load` and `save`.
- `LiveWrite` carries `is_secret` so a provider for untrusted media can refuse to persist a secret value, as `SaveEntry` allows for `save`. Its `Debug` output prints `<redacted>` for the value when `is_secret` is true.
- A provider must return value-free errors, as for `ConfigProvider`: key names, provider names and type names only. A backend driver error that can embed a connection string or a value is reduced by the provider before it returns.
- `LiveConfigProvider`, `LiveFuture` and `LiveWrite` are reached through the public module `live` only.

### Manager API

```rust
impl ConfigManager {
    pub fn enable_live_reads<T>(
        &self,
        key: &ConfigKey<T>,
        provider: Arc<dyn LiveConfigProvider>,
    ) -> Result<(), ConfigError>;
    pub fn disable_live_reads(&self, key: impl AsKeyName);
    pub fn is_live_read_enabled(&self, key: impl AsKeyName) -> bool;
    pub async fn get_async<T: FromConfigValue>(&self, key: &ConfigKey<T>) -> Result<T, ConfigError>;
    pub async fn get_value_async(&self, name: &str) -> Result<ConfigValue, ConfigError>;
    pub async fn set_async<T: IntoConfigValue>(&self, key: &ConfigKey<T>, value: T) -> Result<(), ConfigError>;
}
```

- Ownership: unlike `register_provider`, which borrows a provider for one call, the manager stores the `Arc<dyn LiveConfigProvider>` for the lifetime of the opt-in, in a map from key name to provider inside the same `State`. One provider may serve many keys (one `Arc` clone per key). The caller keeps its own `Arc` to reach provider-specific methods.
- `enable_live_reads` is per key and never implicit: registering a provider, registering a key or calling `set_async` never enables it. Errors: `NotRegistered`; `Registration` (foreign `KeyId`). Enabling an already enabled key replaces its provider. It does not call the provider. The previous provider `Arc` is dropped after the lock is released.
- `enable_live_reads` takes the registered `ConfigKey<T>`; `disable_live_reads` and `is_live_read_enabled` take anything that is `AsKeyName` (a `&str` name or a `&ConfigKey<T>`), so the name form still works for a name that is not registered or not yet registered. `disable_live_reads` removes the opt-in and is a no-op when none exists. `is_live_read_enabled` reports it. `AsKeyName` is sealed and public as `pawells_config::key::AsKeyName`. `reset` clears every opt-in.
- `Debug` for `ConfigManager` adds only the count of live keys.
- `get_async`, `get_value_async` and `set_async` are inherent `async fn`s, so their futures are not `Send` (see above) and none of them needs an executor inside the crate.

### Semantics

- **Sync paths are unchanged.** `get`, `get_from`, `get_value`, `get_required`, `redact`, `redact_section` and `save` never call a live provider and never see a live value. A live value is not cached and is not written into the provider tier.
- **`get_async` on a key without live reads** returns the same result as `get` (or `get_value` for the untyped form): the ordinary DEFAULT < provider < OVERRIDE resolution.
- **`get_async` on a live key** checks registration and `KeyId` (as `get`), clones the provider `Arc` out of the read lock, releases the lock, then awaits `provider.get(name)`. The result is never cached. The live path does not consult the provider tier or the OVERRIDE tier.
  - `Ok(Some(v))`: validated exactly as `get`: finite check, then the key's conversion and validator, then conversion to `T`. A failure is `ConfigError::Validation` with the same redaction as `get` (validator message dropped for a secret key, type names only). The warning handler is not invoked.
  - `Ok(None)` ("no record"): the DEFAULT tier value is used when the key has one, so deleting a stored override reverts to the default; otherwise `ConfigError::NotSet`.
  - `Err(e)`: `ConfigError::Provider(e)`, unchanged. The manager does not retry, time out or fall back.
- **`set_async`** validates and applies the value to the OVERRIDE tier exactly as `set` (so `get` reflects it at once), and only then, for a live key, awaits `provider.set(LiveWrite::new(name, &encoded, key.is_secret()))`. If `set` fails (unregistered, foreign `KeyId`, `NonFinite`, conversion or validator rejection) the provider is never called. If the provider fails, the error is `ConfigError::Provider(e)` and the OVERRIDE stays applied. A provider that does not override `set` fails with `ProviderError::Unsupported`. A key without live reads behaves exactly as `set`.
- **No lock is held across an await.** The read lock is held only to clone the entry and the provider `Arc`; the write lock only for the short `set` commit. Validators, conversions and provider code run with no lock held, so a provider future may call back into the manager.
- **Failure policy: the provider owns "last known good".** The manager returns a provider failure as `ConfigError::Provider`; it never serves stale data, because it cannot tell a transient outage from corruption and the crate has no logger. A backend that wants stale-on-error keeps its own cache, serves it only for recoverable failures, never masks corruption, decryption or key errors, and treats `Ok(None)` as authoritative (it drops the cached value). Reads of that cache are the provider's own contract.
- **Timeouts and cancellation are the caller's.** The crate has no timer. A caller wraps the future in its runtime's timeout. Dropping a `set_async` future after its first poll can leave the OVERRIDE applied without the provider write; it cannot corrupt manager state.
- **Concurrent live calls** on one key have no ordering guarantee beyond what the provider gives.

### MemoryProvider as the reference implementation

`MemoryProvider` also implements `LiveConfigProvider` over the same store as its `ConfigProvider` view: `get` returns the stored value (`Ok(None)` when absent), `set` stores it (it refuses nothing, being in memory, and ignores `is_secret`), and the futures are already complete on first poll (`std::future::ready`). It remains `Send + Sync`.

- `ConfigProvider` and `LiveConfigProvider` both declare `name`; call it fully qualified when both traits are in scope. `MemoryProvider`'s inherent helpers are `insert` and `value`, so `get` and `set` on a concrete value are always the live trait methods.

### wasm32

The live trait, `LiveFuture`, `LiveWrite`, the manager methods and the `MemoryProvider` impl compile unchanged on `wasm32-unknown-unknown`: they use only `core` and `alloc` types and no thread, timer or I/O. No `cfg(target_arch)` appears in a signature. The crate does not depend on `wasm-bindgen-futures`; a browser caller supplies its own executor (for example `spawn_local` in its own crate).

## Determinism and concurrency

- No `HashMap` or `HashSet` on an observable path. Key order and registration order are stable. `EnvProvider` sorts process variables through a `BTreeMap`.
- `ConfigManager`, `ConfigKey<T>`, `ConfigKeyBuilder<T>`, `Section`, `KeyId`, `ConfigValue`, `MemoryProvider` and the error enums are `Send + Sync`; compile-time tests assert it.

## Statistics

`ConfigManager::stats()` returns a std-only `ConfigStats` snapshot; `reset` does not clear it.

- `ConfigStats` fields: `reads`, `writes`, `registrations`, `provider_loads` (each `OutcomeCounts { ok, error }`), `validation_warnings` and `errors_by_kind: [u64; 8]`, aligned with `ConfigError::KINDS`.
- Counted operations: `reads` are `get`, `get_from`, `get_provided`, `get_value` (also behind `get_required`), `get_async` and `get_value_async`; `writes` are `set`, `set_in` and `set_async`; `registrations` is `register`; `provider_loads` is `register_provider`. `validation_warnings` counts provider values skipped by validation with strict validation off.
- Closed outcomes: `ok` and `error`. Closed error kinds, `ConfigError::kind()`: `registration`, `not_registered`, `not_set`, `required`, `validation`, `provider_value`, `invalid_key`, `provider`.
- Redaction: the snapshot holds only integers. It never carries a key name, provider name, path, value or error text; `tests/core_stats.rs` proves it with sentinel values.

## Tests

- Unit tests sit beside the code in `src/` (the manager's in `src/manager/tests.rs`). Integration tests are `tests/core_manager.rs`, `core_strict.rs`, `core_live.rs`, `core_stats.rs`, `core_api_surface.rs` and `global.rs`.
- Tests that run work on another thread wait for it with `recv_timeout`. The timeout is a hang guard only: it turns a deadlock or an endless retry loop into a failure, asserts no timing, and the outcome never depends on how fast the worker runs.
- Tests that touch files use a fresh directory per test (process id, wall-clock nanoseconds and a counter in the name), created with `create_dir`, so an existing directory is never reused; no test depends on a fixed shared temp path being absent.
- Tests never call `std::env::set_var`; process variables come from `EnvSource::Fixed`.

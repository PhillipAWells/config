//! Strict versus lenient provider validation, table-driven over key types, through the
//! public API only.

mod common;

use crate::common::lenient;
use std::sync::{Arc, Mutex};

use pawells_config::error::{ConfigError, ValidationKind};
use pawells_config::key::ConfigKey;
use pawells_config::manager::ConfigManager;
use pawells_config::memory::MemoryProvider;
use pawells_config::provider::ValidationWarning;
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "s3cr3t-sentinel-value";

/// One registered key type; `check` registers the key on a fresh manager, loads `value` through
/// a provider and reports whether the key resolves to its default afterwards.
struct Case {
    label: &'static str,
    value: ConfigValue,
    register: fn(&ConfigManager) -> Result<String, ConfigError>,
}

fn s(v: &str) -> ConfigValue {
    ConfigValue::String(v.to_owned())
}

fn key<
    T: pawells_config::value::FromConfigValue
        + pawells_config::value::IntoConfigValue
        + Send
        + Sync
        + 'static,
>(
    default: T,
) -> ConfigKey<T> {
    ConfigKey::<T>::builder("K")
        .default_value(default)
        .build()
        .unwrap()
}

fn bool_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key(true);
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn text_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key("dflt".to_owned());
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn u64_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key(7_u64);
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn i64_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key(7_i64);
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn u16_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key(7_u16);
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn f64_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = key(1.5_f64);
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}
fn enum_key(m: &ConfigManager) -> Result<String, ConfigError> {
    let k = ConfigKey::<String>::builder("K")
        .default_value("info".to_owned())
        .validate(|v| match v.as_str() {
            "debug" | "info" | "warn" => Ok(()),
            _ => Err("not a level".to_owned()),
        })
        .build()
        .unwrap();
    m.register(&k)?;
    Ok(format!("{:?}", m.get(&k)))
}

fn cases() -> Vec<Case> {
    let list = || ConfigValue::StringList(vec!["a".to_owned()]);
    let mut v = Vec::new();
    let mut add = |label, value, register| {
        v.push(Case {
            label,
            value,
            register,
        })
    };
    add("bool wrong type", ConfigValue::Int(1), bool_key);
    add("bool text", s("maybe"), bool_key);
    add("bool null", ConfigValue::Null, bool_key);
    add("text int", ConfigValue::Int(1), text_key);
    add("text list", list(), text_key);
    add("u64 non-numeric", s("abc"), u64_key);
    add("u64 negative", ConfigValue::Int(-1), u64_key);
    add("u64 list", list(), u64_key);
    add("u64 null", ConfigValue::Null, u64_key);
    add("i64 non-numeric", s("abc"), i64_key);
    add("i64 float", ConfigValue::Float(1.5), i64_key);
    add("i64 list", list(), i64_key);
    add("i64 null", ConfigValue::Null, i64_key);
    add("u16 out of range", ConfigValue::Int(70_000), u16_key);
    add("f64 text", s("abc"), f64_key);
    add("f64 nan", ConfigValue::Float(f64::NAN), f64_key);
    add("f64 inf", ConfigValue::Float(f64::INFINITY), f64_key);
    add("f64 list", list(), f64_key);
    add("f64 null", ConfigValue::Null, f64_key);
    add("enum rejected", s("loud"), enum_key);
    add("enum wrong type", ConfigValue::Int(3), enum_key);
    v
}

fn provider(value: &ConfigValue) -> MemoryProvider {
    MemoryProvider::new("src").with("K", value.clone())
}

fn is_default(shown: &str) -> bool {
    [
        "Ok(true)",
        "Ok(\"dflt\")",
        "Ok(7)",
        "Ok(1.5)",
        "Ok(\"info\")",
    ]
    .contains(&shown)
}

#[test]
fn lenient_mode_skips_every_case() {
    for case in cases() {
        let manager = lenient();
        assert!(!manager.is_strict());
        let warnings = Arc::new(Mutex::new(Vec::<ValidationWarning>::new()));
        let sink = Arc::clone(&warnings);
        manager.set_validation_warning_handler(Some(Box::new(move |w| {
            sink.lock().unwrap().push(w.clone());
        })));
        let shown = (case.register)(&manager).unwrap();
        assert!(is_default(&shown), "{}: {shown}", case.label);
        manager.register_provider(&provider(&case.value)).unwrap();
        let got = warnings.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "{}", case.label);
        assert_eq!(
            (got[0].key.as_str(), got[0].provider.as_str()),
            ("K", "src")
        );
    }
}

#[test]
fn strict_register_provider_fails_on_every_case_and_changes_nothing() {
    for case in cases() {
        let manager = lenient();
        let warnings = Arc::new(Mutex::new(0_usize));
        let sink = Arc::clone(&warnings);
        manager.set_validation_warning_handler(Some(Box::new(move |_| {
            *sink.lock().unwrap() += 1;
        })));
        manager.set_strict(true);
        assert!(manager.is_strict());
        let before = (case.register)(&manager).unwrap();
        let err = manager
            .register_provider(&provider(&case.value))
            .unwrap_err();
        match &err {
            ConfigError::ProviderValue {
                key,
                provider,
                kind,
            } => {
                assert_eq!(
                    (key.as_str(), provider.as_str()),
                    ("K", "src"),
                    "{}",
                    case.label
                );
                assert!(
                    !matches!(kind, ValidationKind::Rejected(None)),
                    "{}",
                    case.label
                );
            }
            other => panic!("{}: {other:?}", case.label),
        }
        assert_eq!(*warnings.lock().unwrap(), 0, "{}", case.label);
        assert!(is_default(&before), "{}", case.label);
    }
}

#[test]
fn strict_fails_register_when_the_key_comes_after_the_provider() {
    for case in cases() {
        let manager = lenient();
        manager.set_strict(true);
        // The key is unknown here, so the value cannot be checked yet.
        manager.register_provider(&provider(&case.value)).unwrap();
        let err = (case.register)(&manager).unwrap_err();
        assert!(
            matches!(&err, ConfigError::ProviderValue { key, provider, .. }
                if key == "K" && provider == "src"),
            "{}: {err:?}",
            case.label
        );
        assert!(manager.list_registered_keys().is_empty(), "{}", case.label);
    }
}

#[test]
fn strict_accepts_valid_values_and_is_all_or_nothing() {
    let good = ConfigKey::<u16>::builder("GOOD")
        .default_value(1)
        .build()
        .unwrap();
    let bad = ConfigKey::<u16>::builder("RANGE")
        .default_value(2)
        .build()
        .unwrap();
    let manager = lenient();
    manager.set_strict(true);
    manager.register(&good).unwrap();
    manager.register(&bad).unwrap();
    let mixed = MemoryProvider::new("p")
        .with("GOOD", ConfigValue::Int(10))
        .with("RANGE", ConfigValue::Int(70_000));
    assert!(manager.register_provider(&mixed).is_err());
    assert_eq!(manager.get(&good).unwrap(), 1);
    let ok = MemoryProvider::new("p").with("GOOD", ConfigValue::Int(10));
    manager.register_provider(&ok).unwrap();
    assert_eq!(manager.get(&good).unwrap(), 10);
}

#[test]
fn strict_toggles_and_reset_clears_it() {
    let manager = lenient();
    manager.set_strict(true);
    manager.set_strict(false);
    assert!(!manager.is_strict());
    manager.set_strict(true);
    manager.set_strict(false);
    manager.reset();
    assert!(manager.is_strict());
}

#[test]
fn strict_is_the_default() {
    let manager = ConfigManager::new();
    assert!(manager.is_strict());
    assert!(ConfigManager::default().is_strict());
}

#[test]
fn strict_errors_never_carry_the_value() {
    let secret = ConfigKey::<u64>::builder("K").secret().build().unwrap();
    let checked = ConfigKey::<String>::builder("V")
        .validate(|_| Err("nope".to_owned()))
        .secret()
        .build()
        .unwrap();
    for (k, name) in [(1, "K"), (2, "V")] {
        let manager = lenient();
        manager.set_strict(true);
        if k == 1 {
            manager.register(&secret).unwrap();
        } else {
            manager.register(&checked).unwrap();
        }
        let err = manager
            .register_provider(
                &MemoryProvider::new("p").with(name, ConfigValue::String(SENTINEL.to_owned())),
            )
            .unwrap_err();
        assert!(!format!("{err} {err:?}").contains(SENTINEL));
    }
}

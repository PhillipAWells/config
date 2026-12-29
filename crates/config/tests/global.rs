#![cfg(feature = "global")]
//! Tests of the process-wide manager through `pawells_config::global`.
//!
//! The default manager is shared by every test in this binary, so each test holds a file-local
//! mutex for its whole body and uses key names no other test uses. No test calls `reset`.

mod common;

use std::sync::{Mutex, MutexGuard};

use pawells_config::error::{ConfigError, ValidationKind};
use pawells_config::global;
use pawells_config::key::{ConfigKey, Section};
use pawells_config::memory::MemoryProvider;
use pawells_config::provider::SaveMode;
use pawells_config::value::ConfigValue;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    common::lock(&SERIAL)
}

fn text(value: &str) -> ConfigValue {
    ConfigValue::String(value.to_owned())
}

#[test]
fn register_set_and_get() {
    let _guard = serial();
    let key = ConfigKey::<u16>::builder("IT_GLOBAL_RSG_PORT")
        .default_value(80)
        .build()
        .unwrap();
    global::manager().register(&key).unwrap();
    // Registering the same key again is a no-op.
    global::manager().register(&key.clone()).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), 80);
    global::manager().set(&key, 81).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), 81);
    assert_eq!(
        global::manager().get_value("IT_GLOBAL_RSG_PORT").unwrap(),
        ConfigValue::Int(81)
    );
    assert_eq!(
        global::manager()
            .list_registered_keys()
            .iter()
            .filter(|name| *name == "IT_GLOBAL_RSG_PORT")
            .count(),
        1
    );
}

#[test]
fn unregistered_and_conflicting_keys_are_rejected() {
    let _guard = serial();
    let key = ConfigKey::<String>::builder("IT_GLOBAL_ERR_NAME")
        .build()
        .unwrap();
    assert_eq!(
        global::manager().get(&key).unwrap_err(),
        ConfigError::NotRegistered {
            key: "IT_GLOBAL_ERR_NAME".to_owned()
        }
    );
    global::manager().register(&key).unwrap();
    assert!(matches!(
        global::manager().get(&key).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    let twin = ConfigKey::<String>::builder("IT_GLOBAL_ERR_NAME")
        .build()
        .unwrap();
    assert!(matches!(
        global::manager().register(&twin).unwrap_err(),
        ConfigError::Registration { .. }
    ));
}

#[test]
fn providers_layer_in_call_order_and_override_wins() {
    let _guard = serial();
    let key = ConfigKey::<String>::builder("IT_GLOBAL_LAYER_NAME")
        .default_value("default".to_owned())
        .build()
        .unwrap();
    global::manager().register(&key).unwrap();

    let first = MemoryProvider::new("first").with("IT_GLOBAL_LAYER_NAME", text("one"));
    let second = MemoryProvider::new("second").with("IT_GLOBAL_LAYER_NAME", text("two"));
    global::manager().register_provider(&first).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), "one");
    global::manager().register_provider(&second).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), "two");
    // Registering the first again moves it back to the top.
    global::manager().register_provider(&first).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), "one");

    global::manager().set(&key, "override".to_owned()).unwrap();
    global::manager().register_provider(&second).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), "override");
}

#[test]
fn provider_value_is_applied_to_a_key_registered_later() {
    let _guard = serial();
    let provider = MemoryProvider::new("early").with("IT_GLOBAL_LATE_NAME", text("preloaded"));
    global::manager().register_provider(&provider).unwrap();
    let key = ConfigKey::<String>::builder("IT_GLOBAL_LATE_NAME")
        .default_value("default".to_owned())
        .build()
        .unwrap();
    global::manager().register(&key).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), "preloaded");
}

#[test]
fn redact_masks_secret_keys() {
    let _guard = serial();
    let secret = ConfigKey::<String>::builder("IT_GLOBAL_RED_SECRET")
        .default_value("hunter2".to_owned())
        .secret()
        .build()
        .unwrap();
    let plain = ConfigKey::<String>::builder("IT_GLOBAL_RED_PLAIN")
        .default_value("shown".to_owned())
        .build()
        .unwrap();
    global::manager().register(&secret).unwrap();
    global::manager().register(&plain).unwrap();
    let view = global::manager().redact();
    assert_eq!(view["IT_GLOBAL_RED_SECRET"], text("***"));
    assert_eq!(view["IT_GLOBAL_RED_PLAIN"], text("shown"));
    assert!(!format!("{view:?}").contains("hunter2"));
}

#[test]
fn secret_validation_failure_carries_no_value() {
    let _guard = serial();
    let key = ConfigKey::<String>::builder("IT_GLOBAL_VAL_SECRET")
        .secret()
        .validate(|v| Err(format!("bad {v}")))
        .build()
        .unwrap();
    global::manager().register(&key).unwrap();
    let err = global::manager()
        .set(&key, "s3cr3t-sentinel-value".to_owned())
        .unwrap_err();
    assert_eq!(
        err,
        ConfigError::Validation {
            key: "IT_GLOBAL_VAL_SECRET".to_owned(),
            kind: ValidationKind::Rejected(None),
        }
    );
    assert!(!format!("{err}{err:?}").contains("s3cr3t"));
}

#[test]
fn save_writes_section_split_entries() {
    let _guard = serial();
    let section = Section::new("itglobalsave");
    let host = section
        .key::<String>("host")
        .default_value("h".to_owned())
        .build()
        .unwrap();
    global::manager().register(&host).unwrap();
    let sink = MemoryProvider::new("sink");
    global::manager().save(&sink, SaveMode::Template).unwrap();
    let saved = sink.saved();
    let entry = saved
        .iter()
        .find(|entry| entry.key == "ITGLOBALSAVE_host")
        .unwrap();
    assert_eq!(entry.section, "ITGLOBALSAVE");
    assert_eq!(entry.field, "host");
    assert_eq!(entry.value, Some(text("h")));
}

#[test]
fn strict_mode_applies_to_the_global_manager() {
    let _guard = serial();
    let key = ConfigKey::<u16>::builder("IT_GLOBAL_STRICT_PORT")
        .default_value(80)
        .build()
        .unwrap();
    global::manager().register(&key).unwrap();
    let bad = MemoryProvider::new("it-global-strict")
        .with("IT_GLOBAL_STRICT_PORT", ConfigValue::Int(70_000));
    let strict = global::manager().register_provider(&bad);
    global::manager().set_strict(false);
    assert!(matches!(strict, Err(ConfigError::ProviderValue { .. })));
    global::manager().register_provider(&bad).unwrap();
    assert_eq!(global::manager().get(&key).unwrap(), 80);
    global::manager().set_strict(true);
}

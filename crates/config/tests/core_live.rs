//! Integration tests for live reads, through the public API only.

mod common;

use crate::common::lenient;
use std::future::ready;
use std::sync::{Arc, Mutex};

use crate::common::block_on;
use pawells_config::error::{ConfigError, ProviderError, ValidationKind};
use pawells_config::key::ConfigKey;
use pawells_config::live::{LiveConfigProvider, LiveFuture, LiveWrite};
use pawells_config::manager::ConfigManager;
use pawells_config::memory::MemoryProvider;
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "s3cr3t-sentinel-value";

fn int_key(name: &str, default: Option<i64>) -> ConfigKey<i64> {
    let builder = ConfigKey::<i64>::builder(name);
    let builder = match default {
        Some(value) => builder.default_value(value),
        None => builder,
    };
    builder.build().unwrap()
}

fn memory() -> (Arc<MemoryProvider>, Arc<dyn LiveConfigProvider>) {
    let typed = Arc::new(MemoryProvider::new("live-memory"));
    let live: Arc<dyn LiveConfigProvider> = typed.clone();
    (typed, live)
}

/// A provider with only `name` and `get`; `set` is the trait default.
struct ReadOnly;

impl LiveConfigProvider for ReadOnly {
    fn name(&self) -> &str {
        "read-only"
    }

    fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
        Box::pin(ready(Ok(None)))
    }
}

/// Records every write as `(key, value, is_secret)`.
#[derive(Default)]
struct Recording {
    writes: Mutex<Vec<(String, ConfigValue, bool)>>,
}

impl LiveConfigProvider for Recording {
    fn name(&self) -> &str {
        "recording"
    }

    fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
        Box::pin(ready(Ok(None)))
    }

    fn set<'a>(&'a self, write: LiveWrite<'a>) -> LiveFuture<'a, ()> {
        self.writes.lock().unwrap().push((
            write.key.to_owned(),
            write.value.clone(),
            write.is_secret,
        ));
        Box::pin(ready(Ok(())))
    }
}

#[test]
fn one_provider_serves_several_keys() {
    let (typed, live) = memory();
    typed.insert("A", ConfigValue::Int(1));
    typed.insert("B", ConfigValue::Int(2));
    let (a, b) = (int_key("A", Some(0)), int_key("B", Some(0)));
    let manager = lenient();
    for key in [&a, &b] {
        manager.register(key).unwrap();
        manager.enable_live_reads(key, Arc::clone(&live)).unwrap();
    }
    assert_eq!(block_on(manager.get_async(&a)).unwrap(), 1);
    assert_eq!(block_on(manager.get_async(&b)).unwrap(), 2);
    assert_eq!(
        block_on(manager.get_value_async("B")).unwrap(),
        ConfigValue::Int(2)
    );
}

#[test]
fn seeded_value_is_live_but_sync_get_shows_default() {
    let (typed, live) = memory();
    typed.insert("PORT", ConfigValue::Int(9000));
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 9000);
    assert_eq!(manager.get(&key).unwrap(), 80);
    // The provider is read on every call.
    typed.insert("PORT", ConfigValue::Int(9001));
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 9001);
}

#[test]
fn set_async_writes_through_and_sets_the_override() {
    let (typed, live) = memory();
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    block_on(manager.set_async(&key, 7070)).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 7070);
    assert_eq!(typed.value("PORT"), Some(ConfigValue::Int(7070)));
    assert_eq!(manager.get(&key).unwrap(), 7070);
}

#[test]
fn get_async_ignores_a_plain_sync_set() {
    let (typed, live) = memory();
    typed.insert("PORT", ConfigValue::Int(9000));
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    manager.set(&key, 1234).unwrap();
    assert_eq!(manager.get(&key).unwrap(), 1234);
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 9000);
}

#[test]
fn absent_record_falls_back_to_the_default() {
    let (_typed, live) = memory();
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 80);
}

#[test]
fn absent_record_without_default_is_not_set() {
    let (_typed, live) = memory();
    let key = int_key("PORT", None);
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    assert_eq!(
        block_on(manager.get_async(&key)),
        Err(ConfigError::NotSet { key: "PORT".into() })
    );
}

#[test]
fn invalid_stored_value_is_a_validation_error() {
    let (typed, live) = memory();
    typed.insert("PORT", ConfigValue::String("not-a-number".into()));
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    let err = block_on(manager.get_async(&key)).unwrap_err();
    assert!(matches!(
        err,
        ConfigError::Validation {
            ref key,
            kind: ValidationKind::TypeMismatch { .. },
        } if key == "PORT"
    ));
}

#[test]
fn invalid_secret_value_never_leaks() {
    let (typed, live) = memory();
    // Wrong type: a string where an integer is expected.
    typed.insert("SECRET_NUM", ConfigValue::String(SENTINEL.into()));
    // Right type, rejected by a validator whose message carries the sentinel.
    typed.insert("SECRET_TXT", ConfigValue::String(SENTINEL.into()));
    let num = ConfigKey::<i64>::builder("SECRET_NUM")
        .secret()
        .build()
        .unwrap();
    let txt = ConfigKey::<String>::builder("SECRET_TXT")
        .secret()
        .validate(|value| Err(format!("rejected {value}")))
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&num).unwrap();
    manager.register(&txt).unwrap();
    manager.enable_live_reads(&num, Arc::clone(&live)).unwrap();
    manager.enable_live_reads(&txt, live).unwrap();

    for err in [
        block_on(manager.get_async(&num)).unwrap_err(),
        block_on(manager.get_async(&txt)).unwrap_err(),
        block_on(manager.get_value_async("SECRET_TXT")).unwrap_err(),
    ] {
        assert!(matches!(err, ConfigError::Validation { .. }), "{err:?}");
        assert!(!err.to_string().contains(SENTINEL));
        assert!(!format!("{err:?}").contains(SENTINEL));
        assert!(!format!("{err:#?}").contains(SENTINEL));
    }
}

#[test]
fn disabling_reverts_to_the_sync_result() {
    let (typed, live) = memory();
    typed.insert("PORT", ConfigValue::Int(9000));
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 9000);
    manager.disable_live_reads("PORT");
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 80);
    manager.set(&key, 5).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 5);
}

#[test]
fn is_live_read_enabled_toggles() {
    let (_typed, live) = memory();
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    assert!(!manager.is_live_read_enabled("PORT"));
    manager.register(&key).unwrap();
    assert!(!manager.is_live_read_enabled("PORT"));
    manager.enable_live_reads(&key, live).unwrap();
    assert!(manager.is_live_read_enabled("PORT"));
    manager.disable_live_reads("PORT");
    assert!(!manager.is_live_read_enabled("PORT"));
}

#[test]
fn live_read_toggles_accept_a_key_or_a_name() {
    let (_typed, live) = memory();
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, live).unwrap();
    assert!(manager.is_live_read_enabled(&key));
    manager.disable_live_reads(&key);
    assert!(!manager.is_live_read_enabled(&key));
    assert!(!manager.is_live_read_enabled("PORT"));
}

#[test]
fn enabling_with_another_provider_replaces_the_first() {
    let (first, first_live) = memory();
    let (second, second_live) = memory();
    first.insert("PORT", ConfigValue::Int(1));
    second.insert("PORT", ConfigValue::Int(2));
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, first_live).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 1);
    manager.enable_live_reads(&key, second_live).unwrap();
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 2);
    block_on(manager.set_async(&key, 3)).unwrap();
    assert_eq!(second.value("PORT"), Some(ConfigValue::Int(3)));
    assert_eq!(first.value("PORT"), Some(ConfigValue::Int(1)));
}

#[test]
fn enable_requires_a_registered_key() {
    let (_typed, live) = memory();
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    assert!(matches!(
        manager.enable_live_reads(&key, live),
        Err(ConfigError::NotRegistered { .. })
    ));
    assert!(!manager.is_live_read_enabled("PORT"));
}

#[test]
fn read_only_provider_rejects_writes_after_the_override_applies() {
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.enable_live_reads(&key, Arc::new(ReadOnly)).unwrap();
    let result = block_on(manager.set_async(&key, 9000));
    assert!(matches!(
        result,
        Err(ConfigError::Provider(ProviderError::Unsupported { .. }))
    ));
    assert_eq!(manager.get(&key).unwrap(), 9000);
}

#[test]
fn set_async_without_live_reads_behaves_as_set() {
    let key = int_key("PORT", Some(80));
    let manager = lenient();
    manager.register(&key).unwrap();
    block_on(manager.set_async(&key, 81)).unwrap();
    assert_eq!(manager.get(&key).unwrap(), 81);
    assert_eq!(block_on(manager.get_async(&key)).unwrap(), 81);
}

#[test]
fn set_async_reports_the_secret_flag_to_the_provider() {
    let recording = Arc::new(Recording::default());
    let live: Arc<dyn LiveConfigProvider> = recording.clone();
    let plain = int_key("PLAIN", Some(1));
    let token = ConfigKey::<String>::builder("TOKEN")
        .secret()
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&plain).unwrap();
    manager.register(&token).unwrap();
    manager
        .enable_live_reads(&plain, Arc::clone(&live))
        .unwrap();
    manager.enable_live_reads(&token, live).unwrap();

    block_on(manager.set_async(&plain, 2)).unwrap();
    block_on(manager.set_async(&token, SENTINEL.to_owned())).unwrap();

    let writes = recording.writes.lock().unwrap();
    assert_eq!(
        *writes,
        vec![
            ("PLAIN".to_owned(), ConfigValue::Int(2), false),
            (
                "TOKEN".to_owned(),
                ConfigValue::String(SENTINEL.to_owned()),
                true
            ),
        ]
    );
}

#[test]
fn sync_providers_layer_independently_of_live_keys() {
    let sync_provider = MemoryProvider::new("sync")
        .with("SYNCED", ConfigValue::Int(11))
        .with("LIVE", ConfigValue::Int(12));
    let (typed, live) = memory();
    typed.insert("LIVE", ConfigValue::Int(99));
    let synced = int_key("SYNCED", Some(0));
    let live_key = int_key("LIVE", Some(0));
    let manager = lenient();
    manager.register(&synced).unwrap();
    manager.register(&live_key).unwrap();
    manager.register_provider(&sync_provider).unwrap();
    manager.enable_live_reads(&live_key, live).unwrap();

    assert_eq!(manager.get(&synced).unwrap(), 11);
    assert_eq!(manager.get(&live_key).unwrap(), 12);
    assert_eq!(block_on(manager.get_async(&synced)).unwrap(), 11);
    assert_eq!(block_on(manager.get_async(&live_key)).unwrap(), 99);
}

#[test]
fn live_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn LiveConfigProvider>();
    assert_send_sync::<Arc<dyn LiveConfigProvider>>();
    assert_send_sync::<ConfigManager>();
    assert_send_sync::<MemoryProvider>();
}

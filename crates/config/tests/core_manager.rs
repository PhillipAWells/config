//! End-to-end tests of `ConfigManager` with `MemoryProvider`, through the public API only.

mod common;

use crate::common::lenient;
use std::sync::{Arc, Mutex};
use std::thread;

use pawells_config::error::{ConfigError, ValidationKind};
use pawells_config::key::{ConfigKey, Section};
use pawells_config::manager::{ConfigManager, Source, Tier};
use pawells_config::memory::MemoryProvider;
use pawells_config::provider::{SaveMode, ValidationWarning};
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "s3cr3t-sentinel-value";

fn text(value: &str) -> ConfigValue {
    ConfigValue::String(value.to_owned())
}

fn string_key(name: &str) -> ConfigKey<String> {
    ConfigKey::<String>::builder(name).build().unwrap()
}

/// Builds provider `A`, `B` or `C` with overlapping key sets.
///
/// `S` is supplied by all three, `BC` by `B` and `C`, `A_ONLY` by `A`, `B_ONLY` by `B`.
fn provider(label: char) -> MemoryProvider {
    let name = label.to_string();
    let value = label.to_ascii_lowercase().to_string();
    let keys: &[&str] = match label {
        'A' => &["S", "A_ONLY"],
        'B' => &["S", "BC", "B_ONLY"],
        'C' => &["S", "BC"],
        other => panic!("unknown provider {other}"),
    };
    keys.iter().fold(MemoryProvider::new(name), |p, key| {
        p.with(*key, text(&value))
    })
}

/// Registers the providers in `order` and resolves the four keys.
fn layered(order: &str, keys_first: bool) -> Vec<(&'static str, String)> {
    let names = ["S", "A_ONLY", "B_ONLY", "BC"];
    let keys: Vec<ConfigKey<String>> = names.iter().map(|n| string_key(n)).collect();
    let manager = lenient();
    if keys_first {
        for key in &keys {
            manager.register(key).unwrap();
        }
    }
    for label in order.chars() {
        manager.register_provider(&provider(label)).unwrap();
    }
    if !keys_first {
        for key in &keys {
            manager.register(key).unwrap();
        }
    }
    names
        .iter()
        .zip(&keys)
        .map(|(name, key)| (*name, manager.get(key).unwrap()))
        .collect()
}

fn expect(pairs: [(&'static str, &str); 4]) -> Vec<(&'static str, String)> {
    pairs
        .into_iter()
        .map(|(key, value)| (key, value.to_owned()))
        .collect()
}

#[test]
fn three_providers_last_registered_wins_per_key() {
    for keys_first in [true, false] {
        assert_eq!(
            layered("ABC", keys_first),
            expect([("S", "c"), ("A_ONLY", "a"), ("B_ONLY", "b"), ("BC", "c")]),
            "ABC keys_first={keys_first}"
        );
    }
}

#[test]
fn every_register_order_permutation_resolves_by_call_order() {
    let orders = ["ABC", "ACB", "BAC", "BCA", "CAB", "CBA"];
    for order in orders {
        for keys_first in [true, false] {
            let resolved = layered(order, keys_first);
            let last_of = |supplying: &str| -> String {
                let winner = order
                    .chars()
                    .rev()
                    .find(|label| supplying.contains(*label))
                    .unwrap();
                winner.to_ascii_lowercase().to_string()
            };
            let wanted = vec![
                ("S", last_of("ABC")),
                ("A_ONLY", last_of("A")),
                ("B_ONLY", last_of("B")),
                ("BC", last_of("BC")),
            ];
            assert_eq!(resolved, wanted, "{order} keys_first={keys_first}");
        }
    }
}

#[test]
fn registering_a_provider_again_moves_it_to_the_top() {
    for keys_first in [true, false] {
        assert_eq!(
            layered("ABCA", keys_first),
            expect([("S", "a"), ("A_ONLY", "a"), ("B_ONLY", "b"), ("BC", "c")]),
            "ABCA keys_first={keys_first}"
        );
    }
}

#[test]
fn keys_may_be_registered_between_providers() {
    let early = string_key("S");
    let late = string_key("BC");
    let manager = lenient();
    manager.register_provider(&provider('A')).unwrap();
    manager.register(&early).unwrap();
    manager.register_provider(&provider('B')).unwrap();
    manager.register(&late).unwrap();
    manager.register_provider(&provider('C')).unwrap();
    assert_eq!(manager.get(&early).unwrap(), "c");
    assert_eq!(manager.get(&late).unwrap(), "c");
    assert_eq!(manager.list_registered_keys(), ["S", "BC"]);
}

#[test]
fn override_beats_providers_and_default_tier_ignores_them() {
    let key = ConfigKey::<String>::builder("S")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&key).unwrap();
    for label in ['A', 'B', 'C'] {
        manager.register_provider(&provider(label)).unwrap();
    }
    assert_eq!(manager.get(&key).unwrap(), "c");
    assert_eq!(manager.get_from(&key, Tier::Default).unwrap(), "d");
    manager.set(&key, "o".to_owned()).unwrap();
    manager.register_provider(&provider('A')).unwrap();
    assert_eq!(manager.get(&key).unwrap(), "o");
    assert_eq!(manager.get_from(&key, Tier::Override).unwrap(), "o");
}

#[test]
fn source_of_names_the_tier_or_provider_that_supplies_the_value() {
    let defaulted = ConfigKey::<String>::builder("S")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let bare = string_key("BARE");
    let a_only = string_key("A_ONLY");
    let manager = lenient();
    assert_eq!(manager.source_of(&defaulted), None, "not registered");
    manager.register(&defaulted).unwrap();
    manager.register(&bare).unwrap();
    manager.register(&a_only).unwrap();
    assert_eq!(manager.source_of(&defaulted), Some(Source::Default));
    assert_eq!(manager.source_of(&bare), None, "no value in any tier");

    manager.register_provider(&provider('A')).unwrap();
    assert_eq!(
        manager.source_of(&defaulted),
        Some(Source::Provider("A".to_owned()))
    );
    assert_eq!(
        manager.source_of(&a_only),
        Some(Source::Provider("A".to_owned()))
    );
    // The last registered provider that supplies the key wins; the key only
    // `A` supplies keeps naming `A`.
    manager.register_provider(&provider('B')).unwrap();
    manager.register_provider(&provider('C')).unwrap();
    assert_eq!(
        manager.source_of(&defaulted),
        Some(Source::Provider("C".to_owned()))
    );
    assert_eq!(
        manager.source_of(&a_only),
        Some(Source::Provider("A".to_owned()))
    );

    // An override beats every provider; the value is never part of the answer.
    manager.set(&defaulted, SENTINEL.to_owned()).unwrap();
    assert_eq!(manager.source_of(&defaulted), Some(Source::Override));
    assert!(!format!("{:?}", manager.source_of(&defaulted)).contains(SENTINEL));

    // A provider value registered before the key is attributed too.
    let late_manager = lenient();
    late_manager.register_provider(&provider('B')).unwrap();
    late_manager.register_provider(&provider('C')).unwrap();
    let late = string_key("BC");
    late_manager.register(&late).unwrap();
    assert_eq!(
        late_manager.source_of(&late),
        Some(Source::Provider("C".to_owned()))
    );

    // Another key under the same name is not the registered one.
    assert_eq!(manager.source_of(&string_key("S")), None);
}

#[test]
fn invalid_later_value_is_skipped_and_earlier_layer_stays() {
    for keys_first in [true, false] {
        let key = ConfigKey::<u16>::builder("PORT").build().unwrap();
        let manager = lenient();
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&log);
        manager.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
            sink.lock()
                .unwrap()
                .push(format!("{}@{}", w.key, w.provider));
        })));
        if keys_first {
            manager.register(&key).unwrap();
        }
        manager
            .register_provider(&MemoryProvider::new("A").with("PORT", ConfigValue::Int(8080)))
            .unwrap();
        manager
            .register_provider(&MemoryProvider::new("B").with("PORT", text("abc")))
            .unwrap();
        if !keys_first {
            manager.register(&key).unwrap();
        }
        assert_eq!(manager.get(&key).unwrap(), 8080, "keys_first={keys_first}");
        assert_eq!(*log.lock().unwrap(), ["PORT@B"], "keys_first={keys_first}");
    }
}

#[test]
fn non_finite_provider_float_is_skipped_with_a_warning_and_register_returns() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let key = ConfigKey::<f64>::builder("RATIO")
                .default_value(0.5)
                .build()
                .unwrap();
            let list_key = ConfigKey::<Vec<f64>>::builder("RATIOS").build().unwrap();
            let manager = lenient();
            let log = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = Arc::clone(&log);
            manager.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
                sink.lock()
                    .unwrap()
                    .push(format!("{}@{}", w.key, w.provider));
            })));
            manager
                .register_provider(
                    &MemoryProvider::new("P")
                        .with("RATIO", ConfigValue::Float(bad))
                        .with("RATIOS", ConfigValue::FloatList(vec![1.0, bad])),
                )
                .unwrap();
            manager.register(&key).unwrap();
            manager.register(&list_key).unwrap();
            let ratio = manager.get(&key).unwrap();
            let ratios = manager.get_value("RATIOS");
            let warnings = log.lock().unwrap().clone();
            let _ = done_tx.send((ratio, ratios.is_err(), warnings));
        });
        // Hang guard only: the timeout bounds a retry loop that never ends so
        // the test fails instead of hanging; it asserts no timing, and the
        // outcome never depends on how fast the worker runs.
        let (ratio, list_unset, warnings) = done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("register hung on {bad}"));
        assert_eq!(ratio, 0.5, "{bad}");
        assert!(list_unset, "{bad}");
        assert_eq!(warnings, ["RATIO@P", "RATIOS@P"], "{bad}");
    }
}

#[test]
fn section_keys_save_as_section_and_field_in_template_mode() {
    let db = Section::new("db");
    let cache = Section::new("cache");
    let host = db
        .key::<String>("host")
        .default_value("localhost".to_owned())
        .description("Database host")
        .build()
        .unwrap();
    let password = db
        .key::<String>("password")
        .default_value("pw-default".to_owned())
        .secret()
        .build()
        .unwrap();
    let ttl = cache.key::<i64>("ttl").default_value(60).build().unwrap();
    let version = ConfigKey::<String>::builder("VERSION")
        .default_value("1.0".to_owned())
        .build()
        .unwrap();

    let manager = lenient();
    manager.register(&host).unwrap();
    manager.register(&password).unwrap();
    manager.register(&ttl).unwrap();
    manager.register(&version).unwrap();
    // The override must not appear in a Template save.
    manager.set(&host, "override-host".to_owned()).unwrap();

    let sink = MemoryProvider::new("sink");
    manager.save(&sink, SaveMode::Template).unwrap();
    assert_eq!(sink.saved_mode(), Some(SaveMode::Template));

    let saved = sink.saved();
    let layout: Vec<(&str, &str, &str)> = saved
        .iter()
        .map(|e| (e.key.as_str(), e.section.as_str(), e.field.as_str()))
        .collect();
    assert_eq!(
        layout,
        [
            ("DB_host", "DB", "host"),
            ("DB_password", "DB", "password"),
            ("CACHE_ttl", "CACHE", "ttl"),
            ("VERSION", "", "VERSION"),
        ]
    );
    assert_eq!(saved[0].value, Some(text("localhost")));
    assert_eq!(saved[0].description.as_deref(), Some("Database host"));
    assert!(!saved[0].is_secret);
    assert!(saved[1].is_secret);
    // A template never hands a provider a secret value, even a default.
    assert_eq!(saved[1].value, None);
    assert!(!format!("{saved:?}").contains("pw-default"));
    assert_eq!(saved[2].value, Some(ConfigValue::Int(60)));
    assert_eq!(saved[3].value, Some(text("1.0")));
}

#[test]
fn snapshot_save_carries_resolved_values_and_none_for_unset() {
    let host = Section::new("db").key::<String>("host").build().unwrap();
    let port = Section::new("db")
        .key::<i64>("port")
        .default_value(5432)
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&host).unwrap();
    manager.register(&port).unwrap();
    manager
        .register_provider(&MemoryProvider::new("p").with("DB_port", ConfigValue::Int(6543)))
        .unwrap();

    let sink = MemoryProvider::new("sink");
    manager.save(&sink, SaveMode::Snapshot).unwrap();
    let saved = sink.saved();
    assert_eq!(saved[0].value, None);
    assert_eq!(saved[1].value, Some(ConfigValue::Int(6543)));
    assert_eq!(sink.saved_mode(), Some(SaveMode::Snapshot));
}

#[test]
fn concurrent_get_on_a_shared_manager() {
    let keys: Vec<ConfigKey<i64>> = (0..4_i64)
        .map(|n| {
            ConfigKey::<i64>::builder(format!("CONC_{n}"))
                .default_value(n)
                .build()
                .unwrap()
        })
        .collect();
    let manager = Arc::new(lenient());
    for key in &keys {
        manager.register(key).unwrap();
    }
    manager
        .register_provider(&MemoryProvider::new("p").with("CONC_3", ConfigValue::Int(33)))
        .unwrap();

    let handles: Vec<_> = (0..8)
        .map(|_| {
            let manager = Arc::clone(&manager);
            let keys = keys.clone();
            thread::spawn(move || {
                for _ in 0..200 {
                    for (n, key) in keys.iter().enumerate() {
                        let expected = if n == 3 { 33 } else { n as i64 };
                        assert_eq!(manager.get(key).unwrap(), expected);
                    }
                    assert_eq!(manager.redact().len(), 4);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

#[test]
fn redact_masks_secrets_only() {
    let token = ConfigKey::<String>::builder("TOKEN")
        .default_value(SENTINEL.to_owned())
        .secret()
        .build()
        .unwrap();
    let name = ConfigKey::<String>::builder("NAME")
        .default_value("shown".to_owned())
        .build()
        .unwrap();
    let unset = string_key("UNSET");
    let manager = lenient();
    manager.register(&token).unwrap();
    manager.register(&name).unwrap();
    manager.register(&unset).unwrap();
    manager.set(&token, format!("{SENTINEL}-override")).unwrap();

    let view = manager.redact();
    assert_eq!(view["TOKEN"], text("***"));
    assert_eq!(view["NAME"], text("shown"));
    assert!(!view.contains_key("UNSET"));
    assert!(!format!("{view:?}").contains(SENTINEL));
    assert!(!format!("{manager:?}").contains(SENTINEL));
}

#[test]
fn is_secret_reads_the_flag_not_the_value() {
    let plain = ConfigKey::<String>::builder("PLAIN_STAR")
        .default_value("***".to_owned())
        .build()
        .unwrap();
    let secret_star = ConfigKey::<String>::builder("SECRET_STAR")
        .default_value("***".to_owned())
        .secret()
        .build()
        .unwrap();
    let secret_unset = ConfigKey::<String>::builder("SECRET_UNSET")
        .secret()
        .build()
        .unwrap();
    let secret_real = ConfigKey::<String>::builder("SECRET_REAL")
        .default_value(SENTINEL.to_owned())
        .secret()
        .build()
        .unwrap();
    let plain_unset = string_key("PLAIN_UNSET");
    let manager = lenient();
    for key in [
        &plain,
        &secret_star,
        &secret_unset,
        &secret_real,
        &plain_unset,
    ] {
        manager.register(key).unwrap();
    }
    manager.set(&plain, "***".to_owned()).unwrap();

    assert_eq!(manager.is_secret("PLAIN_STAR"), Some(false));
    assert_eq!(manager.is_secret("PLAIN_UNSET"), Some(false));
    assert_eq!(manager.is_secret("SECRET_STAR"), Some(true));
    assert_eq!(manager.is_secret("SECRET_UNSET"), Some(true));
    assert_eq!(manager.is_secret("SECRET_REAL"), Some(true));
    assert_eq!(manager.is_secret("NOT_REGISTERED"), None);
    assert!(!format!("{manager:?}").contains(SENTINEL));
}

#[test]
fn secret_validation_failure_message_has_no_value() {
    let secret = ConfigKey::<String>::builder("API_TOKEN")
        .secret()
        .validate(|v| Err(format!("rejected {v}")))
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&secret).unwrap();

    let err = manager.set(&secret, SENTINEL.to_owned()).unwrap_err();
    assert_eq!(
        err,
        ConfigError::Validation {
            key: "API_TOKEN".to_owned(),
            kind: ValidationKind::Rejected(None),
        }
    );
    let shown = format!("{err}{err:?}");
    assert!(!shown.contains(SENTINEL), "{shown}");
    assert!(shown.contains("API_TOKEN"));
}

#[test]
fn secret_validation_failure_from_provider_is_value_free() {
    let secret = ConfigKey::<u16>::builder("PIN").secret().build().unwrap();
    let manager = lenient();
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&log);
    manager.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
        sink.lock().unwrap().push(format!("{w:?}"));
    })));
    manager.register(&secret).unwrap();
    manager
        .register_provider(&MemoryProvider::new("p").with("PIN", text(SENTINEL)))
        .unwrap();
    let recorded = log.lock().unwrap().join("");
    assert!(recorded.contains("PIN"));
    assert!(!recorded.contains(SENTINEL));
    let err = manager.get(&secret).unwrap_err();
    assert!(matches!(err, ConfigError::NotSet { .. }));
    assert!(!format!("{err}{err:?}").contains(SENTINEL));
}

#[test]
fn public_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ConfigManager>();
    assert_send_sync::<ConfigKey<String>>();
    assert_send_sync::<ConfigValue>();
    assert_send_sync::<Section>();
}

#[test]
fn template_passes_none_for_a_secret_and_snapshot_passes_its_value() {
    let token = ConfigKey::<String>::builder("TOKEN")
        .default_value("default-token".to_owned())
        .secret()
        .build()
        .unwrap();
    let host = ConfigKey::<String>::builder("HOST")
        .default_value("localhost".to_owned())
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&token).unwrap();
    manager.register(&host).unwrap();

    let template = MemoryProvider::new("template");
    manager.save(&template, SaveMode::Template).unwrap();
    let saved = template.saved();
    assert_eq!(saved[0].key, "TOKEN");
    assert!(saved[0].is_secret);
    assert_eq!(saved[0].value, None);
    assert_eq!(saved[1].value, Some(text("localhost")));

    let snapshot = MemoryProvider::new("snapshot");
    manager.save(&snapshot, SaveMode::Snapshot).unwrap();
    let saved = snapshot.saved();
    assert_eq!(saved[0].value, Some(text("default-token")));
    assert_eq!(saved[1].value, Some(text("localhost")));
}

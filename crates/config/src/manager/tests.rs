//! Unit tests of the manager, its live reads and its save and redaction paths.

use std::cell::RefCell;
use std::future::{Future, ready};
use std::pin::{Pin, pin};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crate::test_support::{block_on, lenient};

use super::*;
use crate::error::ProviderError;
use crate::key::Section;
use crate::live::{LiveFuture, LiveWrite};
use crate::provider::{SaveEntry, SaveMode};

const SENTINEL: &str = "s3cr3t-sentinel-value";

struct TestProvider {
    name: String,
    values: BTreeMap<String, ConfigValue>,
    fail: bool,
    saved: RefCell<Vec<(Vec<SaveEntry>, SaveMode)>>,
}

impl TestProvider {
    fn new(name: &str, pairs: &[(&str, &str)]) -> Self {
        Self {
            name: name.to_owned(),
            values: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), ConfigValue::String((*v).to_owned())))
                .collect(),
            fail: false,
            saved: RefCell::new(Vec::new()),
        }
    }

    fn with(mut self, key: &str, value: ConfigValue) -> Self {
        self.values.insert(key.to_owned(), value);
        self
    }

    fn failing(name: &str) -> Self {
        let mut provider = Self::new(name, &[("S", "zzz")]);
        provider.fail = true;
        provider
    }
}

impl ConfigProvider for TestProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
        if self.fail {
            Err(ProviderError::Serialization)
        } else {
            Ok(self.values.clone())
        }
    }

    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError> {
        self.saved.borrow_mut().push((entries.to_vec(), mode));
        Ok(())
    }
}

fn string_key(name: &str) -> ConfigKey<String> {
    ConfigKey::<String>::builder(name).build().unwrap()
}

fn text(value: &str) -> ConfigValue {
    ConfigValue::String(value.to_owned())
}

type Recorder = (Arc<Mutex<Vec<String>>>, BoxedWarningHandler);

fn recorder() -> Recorder {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&log);
    let handler = Box::new(move |w: &ValidationWarning| {
        sink.lock()
            .unwrap()
            .push(format!("{}@{}", w.key, w.provider));
    });
    (log, handler)
}

#[test]
fn manager_is_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<ConfigManager>();
    check::<Tier>();
}

#[test]
fn precedence_across_tiers_and_get_from() {
    let key = ConfigKey::<String>::builder("K")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    assert_eq!(m.get(&key).unwrap(), "d");
    m.register_provider(&TestProvider::new("p", &[("K", "p")]))
        .unwrap();
    assert_eq!(m.get(&key).unwrap(), "p");
    m.set(&key, "o".to_owned()).unwrap();
    assert_eq!(m.get(&key).unwrap(), "o");
    assert_eq!(m.get_from(&key, Tier::Default).unwrap(), "d");
    assert_eq!(m.get_provided(&key).unwrap(), "p");
    assert_eq!(m.get_from(&key, Tier::Override).unwrap(), "o");
    m.set_in(&key, "d2".to_owned(), Tier::Default).unwrap();
    assert_eq!(m.get_from(&key, Tier::Default).unwrap(), "d2");
    assert_eq!(m.get(&key).unwrap(), "o");
    assert_eq!(m.get_value("K").unwrap(), text("o"));
}

#[test]
fn unset_and_unregistered_errors() {
    let key = string_key("K");
    let m = lenient();
    assert_eq!(
        m.get(&key).unwrap_err(),
        ConfigError::NotRegistered { key: "K".into() }
    );
    assert!(matches!(
        m.set(&key, "x".into()).unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
    m.register(&key).unwrap();
    assert_eq!(
        m.get(&key).unwrap_err(),
        ConfigError::NotSet { key: "K".into() }
    );
    assert!(matches!(
        m.get_from(&key, Tier::Override).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    assert!(matches!(
        m.get_value("nope").unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
}

#[test]
fn raw_cache_promoted_on_later_register() {
    let m = lenient();
    m.register_provider(&TestProvider::new("p", &[("K", "from-p")]))
        .unwrap();
    let key = string_key("K");
    m.register(&key).unwrap();
    assert_eq!(m.get(&key).unwrap(), "from-p");
    assert!(m.read().raw.is_empty());
}

#[cfg(feature = "env")]
#[test]
fn filtered_env_provider_keeps_unrelated_variables_out_of_the_raw_cache() {
    use crate::env::{EnvProvider, EnvSource};

    let vars = BTreeMap::from([
        ("APP_K".to_owned(), "007".to_owned()),
        ("CLOUD_TOKEN".to_owned(), SENTINEL.to_owned()),
    ]);
    let provider = EnvProvider::new("env")
        .with_source(EnvSource::Fixed(vars))
        .environment_only()
        .with_prefix("APP_");
    let m = lenient();
    m.register_provider(&provider).unwrap();
    {
        let state = m.read();
        assert_eq!(state.raw.keys().collect::<Vec<_>>(), ["APP_K"]);
        assert!(!format!("{:?}", state.raw).contains(SENTINEL));
    }
    // The kept value promotes on a later register, with its original text.
    let key = string_key("APP_K");
    m.register(&key).unwrap();
    assert_eq!(m.get(&key).unwrap(), "007");
    assert!(m.read().raw.is_empty());
}

#[test]
fn discard_unregistered_drops_only_the_raw_cache() {
    let m = lenient();
    let key = string_key("K");
    m.register(&key).unwrap();
    m.register_provider(&TestProvider::new(
        "p",
        &[("K", "v"), ("A", "1"), ("B", "2")],
    ))
    .unwrap();
    assert_eq!(m.discard_unregistered(), 2);
    assert!(m.read().raw.is_empty());
    assert_eq!(m.get(&key).unwrap(), "v");
    assert_eq!(m.discard_unregistered(), 0);
    let later = string_key("A");
    m.register(&later).unwrap();
    assert!(matches!(m.get(&later), Err(ConfigError::NotSet { .. })));
}

#[test]
fn rejected_provider_value_never_replaces_accepted_one() {
    let key = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .build()
        .unwrap();
    let m = lenient();
    let (log, handler) = recorder();
    m.set_validation_warning_handler(Some(handler));
    m.register(&key).unwrap();
    m.register_provider(&TestProvider::new("a", &[]).with("PORT", ConfigValue::Int(8080)))
        .unwrap();
    m.register_provider(&TestProvider::new("b", &[("PORT", "abc")]))
        .unwrap();
    assert_eq!(m.get(&key).unwrap(), 8080);
    assert_eq!(*log.lock().unwrap(), ["PORT@b"]);
}

#[test]
fn warning_for_promoted_invalid_value_has_key_and_provider_only() {
    let key = ConfigKey::<u16>::builder("PORT").secret().build().unwrap();
    let m = lenient();
    let (log, handler) = recorder();
    m.set_validation_warning_handler(Some(handler));
    m.register_provider(&TestProvider::new("env", &[("PORT", SENTINEL)]))
        .unwrap();
    assert!(log.lock().unwrap().is_empty());
    m.register(&key).unwrap();
    let recorded = log.lock().unwrap().clone();
    assert_eq!(recorded, ["PORT@env"]);
    assert!(!recorded.join("").contains(SENTINEL));
    assert!(matches!(
        m.get(&key).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    let warning = ValidationWarning::new(
        "PORT",
        "env",
        ValidationKind::TypeMismatch {
            expected: "u16",
            found: "string",
        },
    );
    assert!(!format!("{warning:?}").contains(SENTINEL));
}

#[test]
fn warnings_carry_the_rejection_kind() {
    let key = ConfigKey::<u16>::builder("PORT").build().unwrap();
    let m = lenient();
    let kinds = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&kinds);
    m.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
        sink.lock().unwrap().push(w.clone());
    })));
    // A pending raw layer and a value for a registered key both report a kind.
    m.register_provider(&TestProvider::new("early", &[("PORT", "x")]))
        .unwrap();
    m.register(&key).unwrap();
    m.register_provider(&TestProvider::new("late", &[]).with("PORT", ConfigValue::Int(70_000)))
        .unwrap();
    assert_eq!(
        *kinds.lock().unwrap(),
        [
            ValidationWarning::new(
                "PORT",
                "early",
                ValidationKind::TypeMismatch {
                    expected: "u16",
                    found: "string"
                }
            ),
            ValidationWarning::new("PORT", "late", ValidationKind::OutOfRange),
        ]
    );
}

fn layered(order: &str, keys_first: bool) -> BTreeMap<&'static str, String> {
    let names = ["S", "A_ONLY", "B_ONLY", "BC"];
    let keys: Vec<ConfigKey<String>> = names.iter().map(|n| string_key(n)).collect();
    let m = lenient();
    if keys_first {
        keys.iter().for_each(|k| m.register(k).unwrap());
    }
    for ch in order.chars() {
        let provider = match ch {
            'A' => TestProvider::new("A", &[("S", "a"), ("A_ONLY", "a")]),
            'B' => TestProvider::new("B", &[("S", "b"), ("B_ONLY", "b"), ("BC", "b")]),
            'C' => TestProvider::new("C", &[("S", "c"), ("BC", "c")]),
            other => panic!("unknown provider {other}"),
        };
        m.register_provider(&provider).unwrap();
    }
    if !keys_first {
        keys.iter().for_each(|k| m.register(k).unwrap());
    }
    names
        .iter()
        .zip(&keys)
        .map(|(n, k)| (*n, m.get(k).unwrap()))
        .collect()
}

fn expect(pairs: [(&'static str, &str); 4]) -> BTreeMap<&'static str, String> {
    pairs.into_iter().map(|(k, v)| (k, v.to_owned())).collect()
}

#[test]
fn last_registered_provider_wins_per_key_in_call_order() {
    for keys_first in [true, false] {
        assert_eq!(
            layered("ABC", keys_first),
            expect([("S", "c"), ("A_ONLY", "a"), ("B_ONLY", "b"), ("BC", "c")]),
            "ABC keys_first={keys_first}"
        );
        assert_eq!(
            layered("ACB", keys_first),
            expect([("S", "b"), ("A_ONLY", "a"), ("B_ONLY", "b"), ("BC", "b")]),
            "ACB keys_first={keys_first}"
        );
        // Registering A again moves it to the top.
        assert_eq!(
            layered("ABCA", keys_first),
            expect([("S", "a"), ("A_ONLY", "a"), ("B_ONLY", "b"), ("BC", "c")]),
            "ABCA keys_first={keys_first}"
        );
    }
}

#[test]
fn invalid_later_value_is_skipped_and_earlier_layer_stays() {
    for keys_first in [true, false] {
        let key = ConfigKey::<u16>::builder("PORT").build().unwrap();
        let m = lenient();
        let (log, handler) = recorder();
        m.set_validation_warning_handler(Some(handler));
        if keys_first {
            m.register(&key).unwrap();
        }
        m.register_provider(&TestProvider::new("A", &[]).with("PORT", ConfigValue::Int(8080)))
            .unwrap();
        m.register_provider(&TestProvider::new("B", &[("PORT", "abc")]))
            .unwrap();
        if !keys_first {
            m.register(&key).unwrap();
        }
        assert_eq!(m.get(&key).unwrap(), 8080, "keys_first={keys_first}");
        assert_eq!(*log.lock().unwrap(), ["PORT@B"], "keys_first={keys_first}");
    }
}

#[test]
fn override_beats_all_layers_and_default_tier_ignores_providers() {
    let key = ConfigKey::<String>::builder("S")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    for name in ["A", "B", "C"] {
        m.register_provider(&TestProvider::new(name, &[("S", name)]))
            .unwrap();
    }
    assert_eq!(m.get(&key).unwrap(), "C");
    assert_eq!(m.get_from(&key, Tier::Default).unwrap(), "d");
    m.set(&key, "o".to_owned()).unwrap();
    m.register_provider(&TestProvider::new("A", &[("S", "late")]))
        .unwrap();
    assert_eq!(m.get(&key).unwrap(), "o");
}

#[test]
fn failing_load_leaves_earlier_layers_untouched() {
    for keys_first in [true, false] {
        let key = string_key("S");
        let m = lenient();
        if keys_first {
            m.register(&key).unwrap();
        }
        m.register_provider(&TestProvider::new("A", &[("S", "a")]))
            .unwrap();
        m.register_provider(&TestProvider::new("B", &[("S", "b")]))
            .unwrap();
        let err = m
            .register_provider(&TestProvider::failing("C"))
            .unwrap_err();
        assert!(matches!(err, ConfigError::Provider(_)));
        if !keys_first {
            m.register(&key).unwrap();
        }
        assert_eq!(m.get(&key).unwrap(), "b", "keys_first={keys_first}");
    }
}

#[test]
fn same_key_id_is_a_no_op_keeping_the_default() {
    let key = ConfigKey::<String>::builder("K")
        .default_value("d1".to_owned())
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    m.set_in(&key, "d2".to_owned(), Tier::Default).unwrap();
    m.register(&key).unwrap();
    m.register(&key.clone()).unwrap();
    assert_eq!(m.get_from(&key, Tier::Default).unwrap(), "d2");
    assert_eq!(m.list_registered_keys(), ["K"]);
}

#[test]
fn different_key_id_is_a_registration_error() {
    let first = string_key("K");
    let second = string_key("K");
    let m = lenient();
    m.register(&first).unwrap();
    let expected = ConfigError::Registration { key: "K".into() };
    assert_eq!(m.register(&second).unwrap_err(), expected);
    assert_eq!(m.get(&second).unwrap_err(), expected);
    assert_eq!(m.set(&second, "x".into()).unwrap_err(), expected);
    assert_eq!(m.get_from(&second, Tier::Default).unwrap_err(), expected);
    m.set(&first, "x".into()).unwrap();
    assert_eq!(m.get(&first).unwrap(), "x");
}

#[test]
fn invalid_default_is_rejected_at_register() {
    let key = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .validate(|p| {
            if *p >= 1024 {
                Ok(())
            } else {
                Err("privileged".to_owned())
            }
        })
        .build()
        .unwrap();
    let m = lenient();
    assert_eq!(
        m.register(&key).unwrap_err(),
        ConfigError::Validation {
            key: "PORT".into(),
            kind: ValidationKind::Rejected(Some("privileged".into()))
        }
    );
    assert!(m.list_registered_keys().is_empty());
}

#[test]
fn non_finite_default_and_set_are_rejected() {
    let bad_default = ConfigKey::<f64>::builder("F")
        .default_value(f64::NAN)
        .build()
        .unwrap();
    let m = lenient();
    assert_eq!(
        m.register(&bad_default).unwrap_err(),
        ConfigError::Validation {
            key: "F".into(),
            kind: ValidationKind::NonFinite
        }
    );
    let list = ConfigKey::<Vec<f64>>::builder("L")
        .default_value(vec![1.0, f64::INFINITY])
        .build()
        .unwrap();
    assert!(matches!(
        m.register(&list).unwrap_err(),
        ConfigError::Validation {
            kind: ValidationKind::NonFinite,
            ..
        }
    ));
    let ok = ConfigKey::<f64>::builder("G")
        .default_value(1.0)
        .build()
        .unwrap();
    m.register(&ok).unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            m.set(&ok, bad).unwrap_err(),
            ConfigError::Validation {
                key: "G".into(),
                kind: ValidationKind::NonFinite
            }
        );
    }
    assert_eq!(m.get(&ok).unwrap(), 1.0);
}

#[test]
fn get_required_matrix() {
    let m = lenient();
    let unset = string_key("UNSET");
    let null = ConfigKey::<Option<String>>::builder("NULL")
        .default_value(None)
        .build()
        .unwrap();
    let empty = ConfigKey::<String>::builder("EMPTY")
        .default_value(String::new())
        .build()
        .unwrap();
    let blank = ConfigKey::<String>::builder("BLANK")
        .default_value("  ".to_owned())
        .build()
        .unwrap();
    let good = ConfigKey::<String>::builder("GOOD")
        .default_value("x".to_owned())
        .build()
        .unwrap();
    let number = ConfigKey::<u16>::builder("NUM")
        .default_value(5)
        .build()
        .unwrap();
    m.register(&unset).unwrap();
    m.register(&null).unwrap();
    m.register(&empty).unwrap();
    m.register(&blank).unwrap();
    m.register(&good).unwrap();
    m.register(&number).unwrap();
    for name in ["UNSET", "NULL", "EMPTY"] {
        let err = m.get_required(name).unwrap_err();
        assert_eq!(err, ConfigError::Required { key: name.into() }, "{name}");
        assert_eq!(
            err.to_string(),
            format!("Missing required configuration value: {name}")
        );
    }
    assert_eq!(m.get_required("BLANK").unwrap(), "  ");
    assert_eq!(m.get_required("GOOD").unwrap(), "x");
    assert_eq!(
        m.get_required("NUM").unwrap_err(),
        ConfigError::Validation {
            key: "NUM".into(),
            kind: ValidationKind::TypeMismatch {
                expected: "string",
                found: "int"
            }
        }
    );
    assert!(matches!(
        m.get_required("MISSING").unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
}

fn save_fixture() -> ConfigManager {
    let m = lenient();
    let db = Section::new("db");
    let host = db
        .key::<String>("host")
        .default_value("h".to_owned())
        .description("Host name")
        .build()
        .unwrap();
    let password = db
        .key::<String>("password")
        .default_value("pw-default".to_owned())
        .secret()
        .build()
        .unwrap();
    let plain = string_key("PLAIN");
    m.register(&host).unwrap();
    m.register(&password).unwrap();
    m.register(&plain).unwrap();
    m.set(&host, "H2".to_owned()).unwrap();
    m.set(&password, "pw-live".to_owned()).unwrap();
    m
}

#[test]
fn save_template_uses_defaults_and_snapshot_uses_resolved() {
    let m = save_fixture();
    let sink = TestProvider::new("sink", &[]);
    m.save(&sink, SaveMode::Template).unwrap();
    m.save(&sink, SaveMode::Snapshot).unwrap();
    let saved = sink.saved.borrow();
    let (template, mode) = &saved[0];
    assert_eq!(*mode, SaveMode::Template);
    let names: Vec<&str> = template.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(names, ["DB_host", "DB_password", "PLAIN"]);
    assert_eq!(template[0].section, "DB");
    assert_eq!(template[0].field, "host");
    assert_eq!(template[0].value, Some(text("h")));
    assert_eq!(template[0].description.as_deref(), Some("Host name"));
    assert!(!template[0].is_secret);
    assert!(template[1].is_secret);
    // The secret default never reaches the provider in a template.
    assert_eq!(template[1].value, None);
    assert!(!format!("{:?}", template[1].value).contains("pw-default"));
    assert_eq!(template[2].section, "");
    assert_eq!(template[2].field, "PLAIN");
    assert_eq!(template[2].value, None);
    let (snapshot, mode) = &saved[1];
    assert_eq!(*mode, SaveMode::Snapshot);
    assert_eq!(snapshot[0].value, Some(text("H2")));
    assert_eq!(snapshot[1].value, Some(text("pw-live")));
    assert_eq!(snapshot[2].value, None);
    assert!(!format!("{snapshot:?}").contains("pw-live"));
}

#[test]
fn snapshot_validation_failure_aborts_the_save() {
    let reject = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&reject);
    let key = ConfigKey::<String>::builder("K")
        .default_value("v".to_owned())
        .validate(move |_| {
            if flag.load(Ordering::SeqCst) {
                Err("bad".to_owned())
            } else {
                Ok(())
            }
        })
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    let sink = TestProvider::new("sink", &[]);
    m.save(&sink, SaveMode::Snapshot).unwrap();
    reject.store(true, Ordering::SeqCst);
    let err = m.save(&sink, SaveMode::Snapshot).unwrap_err();
    assert_eq!(
        err,
        ConfigError::Validation {
            key: "K".into(),
            kind: ValidationKind::Rejected(Some("bad".into()))
        }
    );
    assert_eq!(sink.saved.borrow().len(), 1);
    assert_eq!(m.redact()["K"], text("<invalid>"));
    assert!(matches!(
        m.get(&key).unwrap_err(),
        ConfigError::Validation { .. }
    ));
}

fn sections_of(m: &ConfigManager) -> Vec<(String, String)> {
    let sink = TestProvider::new("sink", &[]);
    m.save(&sink, SaveMode::Template).unwrap();
    let saved = sink.saved.borrow();
    saved[0]
        .0
        .iter()
        .map(|e| (e.section.clone(), e.field.clone()))
        .collect()
}

#[test]
fn namespace_longest_prefix_wins_in_either_order() {
    for short_first in [true, false] {
        let m = lenient();
        let namespaces = [("db", "DB_"), ("replica", "DB_REPLICA_")];
        if short_first {
            for (n, p) in namespaces {
                m.register_namespace(n, p).unwrap();
            }
        } else {
            for (n, p) in namespaces.into_iter().rev() {
                m.register_namespace(n, p).unwrap();
            }
        }
        m.register(&string_key("DB_REPLICA_host")).unwrap();
        m.register(&string_key("DB_port")).unwrap();
        m.register(&string_key("OTHER")).unwrap();
        assert_eq!(
            sections_of(&m),
            [
                ("REPLICA".to_owned(), "host".to_owned()),
                ("DB".to_owned(), "port".to_owned()),
                (String::new(), "OTHER".to_owned()),
            ],
            "short_first={short_first}"
        );
    }
}

#[test]
fn namespace_affects_only_later_registrations_and_rejects_conflicts() {
    let m = lenient();
    m.register(&string_key("DB_early")).unwrap();
    m.register_namespace("db", "DB_").unwrap();
    m.register(&string_key("DB_late")).unwrap();
    assert_eq!(
        sections_of(&m),
        [
            (String::new(), "DB_early".to_owned()),
            ("DB".to_owned(), "late".to_owned())
        ]
    );
    m.register_namespace("DB", "DB_").unwrap();
    assert_eq!(
        m.register_namespace("other", "DB_").unwrap_err(),
        ConfigError::Registration { key: "DB_".into() }
    );
    assert!(matches!(
        m.register_namespace("", "X_").unwrap_err(),
        ConfigError::InvalidKey { .. }
    ));
    assert!(matches!(
        m.register_namespace("x", "").unwrap_err(),
        ConfigError::InvalidKey { .. }
    ));
    for (name, prefix, bad) in [
        ("d b", "DB_", "d b"),
        ("db", "D\nB_", "D\nB_"),
        ("db\u{1b}", "DB_", "db\u{1b}"),
        ("db", "#DB_", "#DB_"),
        ("db", "DB=", "DB="),
    ] {
        let err = m.register_namespace(name, prefix).unwrap_err();
        assert_eq!(
            err,
            ConfigError::InvalidKey {
                key: bad.to_owned()
            }
        );
        assert!(!err.to_string().contains('\n'), "{err}");
    }
    // A section key whose prefix is bound to another section is a conflict.
    let m = lenient();
    m.register_namespace("elsewhere", "DB_").unwrap();
    let key = Section::new("db").key::<String>("host").build().unwrap();
    assert_eq!(
        m.register(&key).unwrap_err(),
        ConfigError::Registration {
            key: "DB_host".into()
        }
    );
    assert!(m.list_registered_keys().is_empty());
}

#[test]
fn redact_hides_secrets_and_omits_unset() {
    let m = lenient();
    let public = ConfigKey::<String>::builder("PUB")
        .default_value("v".to_owned())
        .build()
        .unwrap();
    let secret = ConfigKey::<String>::builder("SEC")
        .default_value(SENTINEL.to_owned())
        .secret()
        .build()
        .unwrap();
    let secret_unset = ConfigKey::<String>::builder("SEC_UNSET")
        .secret()
        .build()
        .unwrap();
    m.register(&public).unwrap();
    m.register(&secret).unwrap();
    m.register(&secret_unset).unwrap();
    m.register(&string_key("UNSET")).unwrap();
    m.set(&public, "ov".to_owned()).unwrap();
    let redacted = m.redact();
    assert_eq!(redacted.len(), 2);
    assert_eq!(redacted["PUB"], text("ov"));
    assert_eq!(redacted["SEC"], text("***"));
    assert!(!format!("{redacted:?}").contains(SENTINEL));
}

#[test]
fn redact_section_filters_by_section() {
    let m = save_fixture();
    let db = m.redact_section("db");
    assert_eq!(
        db.keys().map(String::as_str).collect::<Vec<_>>(),
        ["DB_host", "DB_password"]
    );
    assert_eq!(db["DB_host"], text("H2"));
    assert_eq!(db["DB_password"], text("***"));
    assert_eq!(m.redact_section("DB"), db);
    assert!(m.redact_section("nope").is_empty());
    assert_eq!(m.redact().len(), 2);
}

#[test]
fn list_follows_registration_order() {
    let m = lenient();
    for name in ["B", "A", "C"] {
        m.register(&string_key(name)).unwrap();
    }
    assert_eq!(m.list_registered_keys(), ["B", "A", "C"]);
    m.reset();
    assert!(m.list_registered_keys().is_empty());
    assert!(m.read().handler.is_none());
}

#[test]
fn reset_clears_every_tier() {
    let m = lenient();
    let key = string_key("K");
    m.register(&key).unwrap();
    m.set(&key, "x".to_owned()).unwrap();
    m.register_provider(&TestProvider::new("p", &[("K", "p"), ("RAW", "r")]))
        .unwrap();
    m.reset();
    assert!(matches!(
        m.get(&key).unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
    let again = string_key("K");
    m.register(&again).unwrap();
    assert!(matches!(
        m.get(&again).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
}

#[test]
fn validator_reentering_the_manager_does_not_deadlock() {
    let m = Arc::new(lenient());
    let inner = Arc::clone(&m);
    let key = ConfigKey::<String>::builder("RE")
        .default_value("x".to_owned())
        .validate(move |_| {
            let _ = inner.list_registered_keys();
            inner
                .register_namespace("re", "RE_")
                .map_err(|e| e.to_string())
        })
        .build()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = Arc::clone(&m);
    std::thread::spawn(move || {
        let outcome = (|| -> Result<String, ConfigError> {
            worker.register(&key)?;
            worker.set(&key, "y".to_owned())?;
            worker.register_provider(&TestProvider::new("p", &[("RE", "z")]))?;
            let value = worker.get(&key)?;
            let _ = worker.redact();
            worker.save(&TestProvider::new("sink", &[]), SaveMode::Snapshot)?;
            Ok(value)
        })();
        let _ = tx.send(outcome);
    });
    // Hang guard only: the timeout bounds a deadlock so the test fails instead
    // of hanging; it asserts no timing, and the outcome never depends on how
    // fast the worker runs.
    let outcome = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(outcome.unwrap(), "y");
}

#[test]
fn debug_shows_names_and_counts_but_no_values() {
    let m = lenient();
    let key = ConfigKey::<String>::builder("API_TOKEN")
        .default_value(SENTINEL.to_owned())
        .secret()
        .build()
        .unwrap();
    m.register(&key).unwrap();
    m.set(&key, format!("{SENTINEL}-override")).unwrap();
    m.register_provider(&TestProvider::new(
        "p",
        &[("API_TOKEN", SENTINEL), ("RAW", SENTINEL)],
    ))
    .unwrap();
    for text in [format!("{m:?}"), format!("{m:#?}")] {
        assert!(text.contains("API_TOKEN"));
        assert!(!text.contains(SENTINEL));
    }
}

#[test]
fn poisoned_lock_is_recovered() {
    let m = Arc::new(lenient());
    let key = string_key("K");
    m.register(&key).unwrap();
    let poisoner = Arc::clone(&m);
    let joined = std::thread::spawn(move || {
        let _guard = poisoner.state.write().unwrap();
        panic!("poison the lock");
    })
    .join();
    assert!(joined.is_err());
    assert!(m.state.is_poisoned());
    m.set(&key, "after".to_owned()).unwrap();
    assert_eq!(m.get(&key).unwrap(), "after");
    m.register(&string_key("OTHER")).unwrap();
    assert_eq!(m.list_registered_keys(), ["K", "OTHER"]);
    assert!(!format!("{m:?}").is_empty());
    m.reset();
    assert!(m.list_registered_keys().is_empty());
}

type SetHook = Box<dyn Fn(&LiveWrite<'_>) + Send + Sync>;

/// A recording live provider. `write: None` keeps the trait's default `set`.
struct Stub {
    reply: Mutex<Result<Option<ConfigValue>, ProviderError>>,
    write: Option<Result<(), ProviderError>>,
    reads: Mutex<Vec<String>>,
    writes: Mutex<Vec<(String, ConfigValue, bool)>>,
    on_set: Option<SetHook>,
}

impl Stub {
    fn new(reply: Result<Option<ConfigValue>, ProviderError>) -> Arc<Self> {
        Arc::new(Self::bare(reply, None))
    }

    fn bare(
        reply: Result<Option<ConfigValue>, ProviderError>,
        write: Option<Result<(), ProviderError>>,
    ) -> Self {
        Self {
            reply: Mutex::new(reply),
            write,
            reads: Mutex::new(Vec::new()),
            writes: Mutex::new(Vec::new()),
            on_set: None,
        }
    }

    fn writable(reply: Result<Option<ConfigValue>, ProviderError>) -> Arc<Self> {
        Arc::new(Self::bare(reply, Some(Ok(()))))
    }

    fn read_count(&self) -> usize {
        self.reads.lock().unwrap().len()
    }
}

impl LiveConfigProvider for Stub {
    fn name(&self) -> &str {
        "stub"
    }

    fn get<'a>(&'a self, key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
        self.reads.lock().unwrap().push(key.to_owned());
        Box::pin(ready(self.reply.lock().unwrap().clone()))
    }

    fn set<'a>(&'a self, write: LiveWrite<'a>) -> LiveFuture<'a, ()> {
        let Some(result) = &self.write else {
            return Box::pin(ready(Err(ProviderError::Unsupported { provider: "live" })));
        };
        if let Some(hook) = &self.on_set {
            hook(&write);
        }
        self.writes.lock().unwrap().push((
            write.key.to_owned(),
            write.value.clone(),
            write.is_secret,
        ));
        Box::pin(ready(result.clone()))
    }
}

/// Resolves with `value` after returning `Pending` once.
struct PendingOnce<T>(Option<T>, bool);

impl<T: Unpin> Future for PendingOnce<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        if self.1 {
            self.1 = false;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        match self.0.take() {
            Some(value) => Poll::Ready(value),
            None => Poll::Pending,
        }
    }
}

struct Slow;

impl LiveConfigProvider for Slow {
    fn name(&self) -> &str {
        "slow"
    }

    fn get<'a>(&'a self, _key: &'a str) -> LiveFuture<'a, Option<ConfigValue>> {
        Box::pin(PendingOnce(Some(Ok(Some(text("live")))), true))
    }

    fn set<'a>(&'a self, _write: LiveWrite<'a>) -> LiveFuture<'a, ()> {
        Box::pin(PendingOnce(Some(Ok(())), true))
    }
}

fn live_fixture(provider: Arc<Stub>) -> (ConfigManager, ConfigKey<String>, Arc<Stub>) {
    let key = ConfigKey::<String>::builder("K")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    m.enable_live_reads(&key, provider.clone()).unwrap();
    (m, key, provider)
}

#[test]
fn live_state_is_send_sync_and_new_is_const() {
    static M: ConfigManager = ConfigManager::new();
    assert!(!M.is_live_read_enabled("K"));
    fn check<T: Send + Sync + ?Sized>() {}
    check::<ConfigManager>();
    check::<dyn LiveConfigProvider>();
}

#[test]
fn get_async_without_live_reads_equals_get() {
    let key = ConfigKey::<String>::builder("K")
        .default_value("d".to_owned())
        .build()
        .unwrap();
    let other = string_key("OTHER");
    let m = lenient();
    m.register(&key).unwrap();
    m.register(&other).unwrap();
    assert_eq!(block_on(m.get_async(&key)), m.get(&key));
    m.register_provider(&TestProvider::new("p", &[("K", "p")]))
        .unwrap();
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "p");
    m.set(&key, "o".to_owned()).unwrap();
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "o");
    assert_eq!(block_on(m.get_value_async("K")), m.get_value("K"));
    assert_eq!(block_on(m.get_async(&other)), m.get(&other));
    assert!(matches!(
        block_on(m.get_async(&other)).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    let missing = string_key("MISSING");
    assert_eq!(block_on(m.get_async(&missing)), m.get(&missing));
    let foreign = string_key("K");
    assert_eq!(block_on(m.get_async(&foreign)), m.get(&foreign));
    assert!(matches!(
        block_on(m.get_value_async("MISSING")).unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
}

#[test]
fn live_get_ignores_override_and_provider_tiers_and_never_caches() {
    let (m, key, stub) = live_fixture(Stub::new(Ok(Some(text("live-1")))));
    m.register_provider(&TestProvider::new("p", &[("K", "p")]))
        .unwrap();
    m.set(&key, "o".to_owned()).unwrap();
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "live-1");
    assert_eq!(block_on(m.get_value_async("K")).unwrap(), text("live-1"));
    *stub.reply.lock().unwrap() = Ok(Some(text("live-2")));
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "live-2");
    assert_eq!(stub.read_count(), 3);
    // The sync paths never see the live value.
    assert_eq!(m.get(&key).unwrap(), "o");
    assert_eq!(m.get_value("K").unwrap(), text("o"));
    assert_eq!(m.get_from(&key, Tier::Default).unwrap(), "d");
    assert_eq!(stub.read_count(), 3);
}

#[test]
fn live_no_record_falls_back_to_default_else_not_set() {
    let (m, key, stub) = live_fixture(Stub::new(Ok(None)));
    m.set(&key, "o".to_owned()).unwrap();
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "d");
    assert_eq!(block_on(m.get_value_async("K")).unwrap(), text("d"));
    let bare = string_key("BARE");
    m.register(&bare).unwrap();
    m.enable_live_reads(&bare, stub).unwrap();
    assert_eq!(
        block_on(m.get_async(&bare)).unwrap_err(),
        ConfigError::NotSet { key: "BARE".into() }
    );
}

#[test]
fn live_provider_error_surfaces_as_provider_error() {
    let failure = ProviderError::Parse { line: 1, column: 2 };
    let (m, key, _) = live_fixture(Stub::new(Err(failure.clone())));
    m.set(&key, "o".to_owned()).unwrap();
    let expected = ConfigError::Provider(failure);
    assert_eq!(block_on(m.get_async(&key)).unwrap_err(), expected);
    assert_eq!(block_on(m.get_value_async("K")).unwrap_err(), expected);
}

#[test]
fn live_values_are_validated_like_get_and_secrets_stay_hidden() {
    let key = ConfigKey::<String>::builder("TOKEN")
        .secret()
        .validate(|v| Err(format!("rejected {v}")))
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    let stub = Stub::new(Ok(Some(text(SENTINEL))));
    m.enable_live_reads(&key, stub).unwrap();
    let err = block_on(m.get_async(&key)).unwrap_err();
    assert!(matches!(err, ConfigError::Validation { .. }));
    let err_value = block_on(m.get_value_async("TOKEN")).unwrap_err();
    assert_eq!(err, err_value);
    for shown in [
        format!("{err}"),
        format!("{err:?}"),
        format!("{m:?}"),
        format!("{m:#?}"),
    ] {
        assert!(!shown.contains(SENTINEL), "{shown}");
    }
    // Conversion failure carries type names only.
    let number = ConfigKey::<u16>::builder("N").secret().build().unwrap();
    m.register(&number).unwrap();
    m.enable_live_reads(&number, Stub::new(Ok(Some(text(SENTINEL)))))
        .unwrap();
    let err = block_on(m.get_async(&number)).unwrap_err();
    assert!(matches!(
        err,
        ConfigError::Validation {
            kind: ValidationKind::TypeMismatch { .. },
            ..
        }
    ));
    assert!(!format!("{err} {err:?}").contains(SENTINEL));
    // Non-finite values are rejected like `get`.
    let ratio = ConfigKey::<f64>::builder("R").build().unwrap();
    m.register(&ratio).unwrap();
    m.enable_live_reads(&ratio, Stub::new(Ok(Some(ConfigValue::Float(f64::NAN)))))
        .unwrap();
    assert!(matches!(
        block_on(m.get_async(&ratio)).unwrap_err(),
        ConfigError::Validation {
            kind: ValidationKind::NonFinite,
            ..
        }
    ));
}

#[test]
fn set_async_applies_override_before_calling_the_provider() {
    let key = ConfigKey::<String>::builder("K")
        .default_value("d".to_owned())
        .secret()
        .build()
        .unwrap();
    let m = Arc::new(lenient());
    m.register(&key).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut stub = Stub::bare(Ok(None), Some(Ok(())));
    let (manager, probe, sink) = (Arc::clone(&m), key.clone(), Arc::clone(&seen));
    stub.on_set = Some(Box::new(move |_| {
        sink.lock().unwrap().push(manager.get(&probe).unwrap());
    }));
    let stub = Arc::new(stub);
    m.enable_live_reads(&key, stub.clone()).unwrap();
    block_on(m.set_async(&key, "new".to_owned())).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["new"]);
    assert_eq!(
        *stub.writes.lock().unwrap(),
        [("K".to_owned(), text("new"), true)]
    );
    assert_eq!(m.get(&key).unwrap(), "new");
}

#[test]
fn set_async_does_not_call_the_provider_when_set_fails() {
    let key = ConfigKey::<f64>::builder("F")
        .validate(|v| {
            if *v < 10.0 {
                Ok(())
            } else {
                Err("big".to_owned())
            }
        })
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    let stub = Stub::writable(Ok(None));
    m.enable_live_reads(&key, stub.clone()).unwrap();
    assert!(matches!(
        block_on(m.set_async(&key, 99.0)).unwrap_err(),
        ConfigError::Validation { .. }
    ));
    assert!(matches!(
        block_on(m.set_async(&key, f64::NAN)).unwrap_err(),
        ConfigError::Validation {
            kind: ValidationKind::NonFinite,
            ..
        }
    ));
    let missing = string_key("MISSING");
    assert!(matches!(
        block_on(m.set_async(&missing, "x".to_owned())).unwrap_err(),
        ConfigError::NotRegistered { .. }
    ));
    let foreign = ConfigKey::<f64>::builder("F").build().unwrap();
    assert!(matches!(
        block_on(m.set_async(&foreign, 1.0)).unwrap_err(),
        ConfigError::Registration { .. }
    ));
    assert!(stub.writes.lock().unwrap().is_empty());
    assert!(m.get(&key).is_err());
}

#[test]
fn set_async_provider_failure_keeps_the_override() {
    let failure = ProviderError::Serialization;
    let key = string_key("K");
    let m = lenient();
    m.register(&key).unwrap();
    let stub = Arc::new(Stub::bare(Ok(None), Some(Err(failure.clone()))));
    m.enable_live_reads(&key, stub).unwrap();
    assert_eq!(
        block_on(m.set_async(&key, "kept".to_owned())).unwrap_err(),
        ConfigError::Provider(failure)
    );
    assert_eq!(m.get(&key).unwrap(), "kept");
}

#[test]
fn set_async_without_a_set_override_is_unsupported() {
    let (m, key, _) = live_fixture(Stub::new(Ok(None)));
    assert_eq!(
        block_on(m.set_async(&key, "x".to_owned())).unwrap_err(),
        ConfigError::Provider(ProviderError::Unsupported { provider: "live" })
    );
    assert_eq!(m.get(&key).unwrap(), "x");
}

#[test]
fn set_async_without_live_reads_equals_set() {
    let key = string_key("K");
    let m = lenient();
    m.register(&key).unwrap();
    block_on(m.set_async(&key, "v".to_owned())).unwrap();
    assert_eq!(m.get(&key).unwrap(), "v");
    let stub = Stub::writable(Ok(None));
    let other = string_key("OTHER");
    m.register(&other).unwrap();
    m.enable_live_reads(&other, stub.clone()).unwrap();
    block_on(m.set_async(&key, "w".to_owned())).unwrap();
    assert!(stub.writes.lock().unwrap().is_empty());
}

#[test]
fn enable_disable_replace_and_reset() {
    let key = string_key("K");
    let m = lenient();
    assert_eq!(
        m.enable_live_reads(&key, Stub::new(Ok(None))).unwrap_err(),
        ConfigError::NotRegistered { key: "K".into() }
    );
    m.register(&key).unwrap();
    let foreign = string_key("K");
    assert_eq!(
        m.enable_live_reads(&foreign, Stub::new(Ok(None)))
            .unwrap_err(),
        ConfigError::Registration { key: "K".into() }
    );
    assert!(!m.is_live_read_enabled("K"));
    let first = Stub::new(Ok(Some(text("first"))));
    m.enable_live_reads(&key, first.clone()).unwrap();
    assert!(m.is_live_read_enabled("K"));
    assert_eq!(Arc::strong_count(&first), 2);
    let second = Stub::new(Ok(Some(text("second"))));
    m.enable_live_reads(&key, second.clone()).unwrap();
    assert_eq!(Arc::strong_count(&first), 1);
    assert_eq!(block_on(m.get_async(&key)).unwrap(), "second");
    assert_eq!(first.read_count(), 0);
    assert!(format!("{m:?}").contains("live: 1"));
    m.disable_live_reads("ABSENT");
    m.disable_live_reads("K");
    m.disable_live_reads("K");
    assert!(!m.is_live_read_enabled("K"));
    assert_eq!(
        block_on(m.get_async(&key)).unwrap_err(),
        ConfigError::NotSet { key: "K".into() }
    );
    m.enable_live_reads(&key, second.clone()).unwrap();
    m.reset();
    assert!(!m.is_live_read_enabled("K"));
    assert!(m.read().live.is_empty());
    assert_eq!(Arc::strong_count(&second), 1);
}

/// Runs `action` on another thread and fails if it does not finish.
fn finishes_promptly<R: Send + 'static>(action: impl FnOnce() -> R + Send + 'static) -> R {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(action());
    });
    // Hang guard only: the timeout bounds a deadlock so the test fails instead
    // of hanging; it asserts no timing, and the outcome never depends on how
    // fast the worker runs.
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn no_lock_is_held_across_an_await() {
    let key = string_key("K");
    let m = Arc::new(lenient());
    m.register(&key).unwrap();
    m.enable_live_reads(&key, Arc::new(Slow)).unwrap();
    let mut cx = Context::from_waker(Waker::noop());

    let mut read = pin!(m.get_async(&key));
    assert!(read.as_mut().poll(&mut cx).is_pending());
    let (worker, probe) = (Arc::clone(&m), key.clone());
    let seen = finishes_promptly(move || {
        worker.set(&probe, "mid".to_owned()).unwrap();
        worker.enable_live_reads(&probe, Arc::new(Slow)).unwrap();
        worker.get(&probe).unwrap()
    });
    assert_eq!(seen, "mid");
    assert_eq!(block_on(read).unwrap(), "live");

    let mut write = pin!(m.set_async(&key, "w".to_owned()));
    assert!(write.as_mut().poll(&mut cx).is_pending());
    assert_eq!(m.get(&key).unwrap(), "w");
    let (worker, probe) = (Arc::clone(&m), key.clone());
    let seen = finishes_promptly(move || {
        worker.set(&probe, "mid2".to_owned()).unwrap();
        worker.get(&probe).unwrap()
    });
    assert_eq!(seen, "mid2");
    block_on(write).unwrap();
    assert_eq!(m.get(&key).unwrap(), "mid2");
}

#[test]
fn handler_can_be_replaced_and_cleared() {
    let key = ConfigKey::<u16>::builder("PORT").build().unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    let (first, handler) = recorder();
    m.set_validation_warning_handler(Some(handler));
    m.register_provider(&TestProvider::new("p", &[("PORT", "x")]))
        .unwrap();
    let (second, handler) = recorder();
    m.set_validation_warning_handler(Some(handler));
    m.register_provider(&TestProvider::new("q", &[("PORT", "y")]))
        .unwrap();
    m.set_validation_warning_handler(None);
    m.register_provider(&TestProvider::new("r", &[("PORT", "z")]))
        .unwrap();
    assert_eq!(*first.lock().unwrap(), ["PORT@p"]);
    assert_eq!(*second.lock().unwrap(), ["PORT@q"]);
}

#[test]
fn reload_keeps_a_key_the_provider_no_longer_supplies() {
    let a = string_key("A");
    let b = string_key("B");
    let m = lenient();
    m.register(&a).unwrap();
    m.register(&b).unwrap();
    m.register_provider(&TestProvider::new("p", &[("A", "1"), ("B", "2")]))
        .unwrap();
    // The same provider again, without B: A is replaced, B keeps its value.
    m.register_provider(&TestProvider::new("p", &[("A", "3")]))
        .unwrap();
    assert_eq!(m.get(&a).unwrap(), "3");
    assert_eq!(m.get_provided(&b).unwrap(), "2");
    m.reset();
    assert!(m.list_registered_keys().is_empty());
}

#[test]
fn namespace_key_equal_to_a_prefix_falls_back_to_a_shorter_one() {
    let m = lenient();
    m.register_namespace("db", "DB_").unwrap();
    m.register_namespace("replica", "DB_REPLICA_").unwrap();
    m.register_namespace("multi", "Ä_").unwrap();
    // A name equal to a prefix leaves no field for it, so the shorter prefix wins.
    m.register(&string_key("DB_REPLICA_")).unwrap();
    m.register(&string_key("Ä_ö")).unwrap();
    m.register(&string_key("DB_")).unwrap();
    assert_eq!(
        sections_of(&m),
        [
            ("DB".to_owned(), "REPLICA_".to_owned()),
            ("MULTI".to_owned(), "ö".to_owned()),
            (String::new(), "DB_".to_owned()),
        ]
    );
}

/// A `String` wrapper that counts its conversions from a `ConfigValue`.
#[derive(Debug, PartialEq)]
struct Counted(String);

static COUNTED_CONVERSIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl FromConfigValue for Counted {
    const TYPE_NAME: &'static str = "counted";

    fn from_config_value(value: &ConfigValue) -> Result<Self, crate::value::ValueError> {
        COUNTED_CONVERSIONS.fetch_add(1, Ordering::SeqCst);
        String::from_config_value(value).map(Counted)
    }
}

impl IntoConfigValue for Counted {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::String(self.0)
    }
}

#[test]
fn typed_read_converts_once_and_runs_the_validator_once() {
    use std::sync::atomic::AtomicUsize;

    let checks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&checks);
    let key = ConfigKey::<Counted>::builder("COUNTED")
        .default_value(Counted("d".to_owned()))
        .validate(move |value| {
            seen.fetch_add(1, Ordering::SeqCst);
            if value.0.is_empty() {
                Err("empty".to_owned())
            } else {
                Ok(())
            }
        })
        .build()
        .unwrap();
    let m = lenient();
    m.register(&key).unwrap();
    m.register_provider(&TestProvider::new("p", &[("COUNTED", "p")]))
        .unwrap();

    // The only test that converts `Counted`, so the static counter is private
    // to it.
    type Read<'a> = Box<dyn Fn() -> Result<Counted, ConfigError> + 'a>;
    let reads: [(&str, Read<'_>); 4] = [
        ("get", Box::new(|| m.get(&key))),
        ("get_from", Box::new(|| m.get_from(&key, Tier::Default))),
        ("get_provided", Box::new(|| m.get_provided(&key))),
        ("get_async", Box::new(|| block_on(m.get_async(&key)))),
    ];
    for (name, read) in reads {
        let conversions = COUNTED_CONVERSIONS.load(Ordering::SeqCst);
        let validations = checks.load(Ordering::SeqCst);
        assert!(read().is_ok(), "{name}");
        assert_eq!(
            COUNTED_CONVERSIONS.load(Ordering::SeqCst) - conversions,
            1,
            "{name}"
        );
        assert_eq!(checks.load(Ordering::SeqCst) - validations, 1, "{name}");
    }
}

#[test]
fn typed_and_untyped_reads_fail_alike_after_the_validator_changes() {
    for secret in [false, true] {
        let strict = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&strict);
        let mut builder = ConfigKey::<u16>::builder("PORT")
            .default_value(80)
            .validate(move |_| {
                if flag.load(Ordering::SeqCst) {
                    Err(SENTINEL.to_owned())
                } else {
                    Ok(())
                }
            });
        if secret {
            builder = builder.secret();
        }
        let key = builder.build().unwrap();
        let m = lenient();
        m.register(&key).unwrap();
        strict.store(true, Ordering::SeqCst);
        let typed = m.get(&key).unwrap_err();
        assert_eq!(typed, m.get_value("PORT").unwrap_err(), "secret={secret}");
        let expected = if secret {
            ValidationKind::Rejected(None)
        } else {
            ValidationKind::Rejected(Some(SENTINEL.to_owned()))
        };
        assert_eq!(
            typed,
            ConfigError::Validation {
                key: "PORT".to_owned(),
                kind: expected,
            }
        );
    }
}

#[test]
fn redact_skips_the_validator_of_secret_keys() {
    use std::sync::atomic::AtomicUsize;

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let token = ConfigKey::<String>::builder("TOKEN")
        .default_value(SENTINEL.to_owned())
        .validate(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .secret()
        .build()
        .unwrap();
    let m = lenient();
    m.register(&token).unwrap();
    let before = calls.load(Ordering::SeqCst);
    assert_eq!(m.redact()["TOKEN"], text("***"));
    assert_eq!(m.redact_section("").len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), before);
}

#[test]
fn register_retries_when_a_validator_changes_the_raw_layers() {
    use std::sync::atomic::AtomicUsize;

    let m = Arc::new(lenient());
    m.register_provider(&TestProvider::new("first", &[("K", "v1")]))
        .unwrap();
    let inner = Arc::clone(&m);
    let fired = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let key = ConfigKey::<String>::builder("K")
        .validate(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            // One shot: a second provider adds a layer for the unregistered key.
            if !fired.swap(true, Ordering::SeqCst) {
                inner
                    .register_provider(&TestProvider::new("second", &[("K", "v2")]))
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    m.register(&key).unwrap();
    // First pass: one layer; the retry validates both layers.
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(m.get_provided(&key).unwrap(), "v2");
    assert!(m.read().raw.is_empty());
    // Both layers were kept in order: reloading `first` moves it to the top.
    m.register_provider(&TestProvider::new("first", &[("K", "v1")]))
        .unwrap();
    assert_eq!(m.get(&key).unwrap(), "v1");
}

#[test]
fn register_provider_retries_when_a_validator_registers_a_loaded_key() {
    let m = Arc::new(lenient());
    let late = string_key("K");
    let inner = Arc::clone(&m);
    let fired = Arc::new(AtomicBool::new(false));
    let to_register = late.clone();
    let trigger = ConfigKey::<String>::builder("J")
        .validate(move |_| {
            if !fired.swap(true, Ordering::SeqCst) {
                inner
                    .register(&to_register)
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    m.register(&trigger).unwrap();
    m.register_provider(&TestProvider::new("p", &[("J", "j"), ("K", "k")]))
        .unwrap();
    assert_eq!(m.get(&trigger).unwrap(), "j");
    // Without the retry, K's value would sit in the raw cache although K is
    // registered, and K would read as unset.
    assert_eq!(m.get_provided(&late).unwrap(), "k");
    assert!(m.read().raw.is_empty());
    assert_eq!(m.list_registered_keys(), ["J", "K"]);
}

#[test]
fn register_takes_the_mutation_turn_after_the_optimistic_attempts() {
    let limit = OPTIMISTIC_ATTEMPTS + 2;
    let m = Arc::new(lenient());
    m.register_provider(&TestProvider::new("p0", &[("K", "v0")]))
        .unwrap();
    let inner = Arc::clone(&m);
    // How many layers were added, and whether the turn was held at each addition.
    let added = Arc::new(Mutex::new(Vec::<bool>::new()));
    let log = Arc::clone(&added);
    let key = ConfigKey::<String>::builder("K")
        .validate(move |value| {
            let mut log = log.lock().unwrap();
            let newest = format!("v{}", log.len());
            // Exactly one perturbation per attempt: only the newest layer adds another.
            if *value == newest && log.len() < limit {
                log.push(inner.turn_holder().is_some());
                let next = log.len();
                drop(log);
                inner
                    .register_provider(&TestProvider::new(
                        &format!("p{next}"),
                        &[("K", &format!("v{next}"))],
                    ))
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    m.register(&key).unwrap();

    let added = added.lock().unwrap().clone();
    let mut expected = vec![false; OPTIMISTIC_ATTEMPTS];
    expected.extend([true, true]);
    assert_eq!(added, expected);
    assert!(m.turn_holder().is_none(), "the turn is handed back");
    assert_eq!(m.get(&key).unwrap(), format!("v{limit}"));
    // The turn does not outlive the call: an unrelated register still works.
    m.register(&string_key("OTHER")).unwrap();
}

#[test]
fn turn_is_handed_back_when_a_validator_panics() {
    let m = lenient();
    let mut turn = None;
    m.pace(OPTIMISTIC_ATTEMPTS, &mut turn);
    assert!(m.turn_holder().is_some());
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _turn = turn;
        panic!("validator panicked");
    }));
    assert!(outcome.is_err());
    assert!(m.turn_holder().is_none());
}

#[test]
fn a_call_from_a_validator_on_another_thread_passes_the_turn() {
    // The main thread stands for a turn holder that waits on a lock the
    // worker's validator holds: the validator's call back into the manager
    // must not wait for the turn, or the two threads deadlock.
    let m = Arc::new(lenient());
    let user_lock = Arc::new(Mutex::new(()));
    let (inside_tx, inside_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    // A `Receiver` is not `Sync`; the validator must be.
    let go_rx = Mutex::new(go_rx);
    let (done_tx, done_rx) = mpsc::channel();
    let inner = Arc::clone(&m);
    let held = Arc::clone(&user_lock);
    let nested = string_key("NESTED");
    let outer = ConfigKey::<String>::builder("OUTER")
        .default_value("x".to_owned())
        .validate(move |_| {
            let _guard = held.lock().map_err(|err| err.to_string())?;
            inside_tx.send(()).map_err(|err| err.to_string())?;
            go_rx
                .lock()
                .map_err(|err| err.to_string())?
                .recv_timeout(Duration::from_secs(10))
                .map_err(|err| err.to_string())?;
            inner.register(&nested).map_err(|err| err.to_string())
        })
        .build()
        .unwrap();
    let worker = Arc::clone(&m);
    std::thread::spawn(move || {
        let _ = done_tx.send(worker.register(&outer));
    });

    inside_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut turn = None;
    m.pace(OPTIMISTIC_ATTEMPTS, &mut turn);
    assert!(m.turn_holder().is_some());
    go_tx.send(()).unwrap();
    // Still holding the turn, wait for the lock the validator holds.
    let worker_result = done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(user_lock.lock().unwrap());
    drop(turn);
    worker_result.unwrap();
    assert_eq!(m.list_registered_keys(), ["NESTED", "OUTER"]);
    assert!(
        !in_validator(),
        "the marker is cleared after the validators"
    );
}

#[test]
fn a_caller_does_not_wait_for_a_turn_holder_that_is_validating() {
    // The main thread stands for a turn holder whose validator waits for
    // another thread's top-level `register` to return. That call must not
    // wait for the turn meanwhile, or the two deadlock.
    let m = Arc::new(lenient());
    assert!(m.validating(None).is_none(), "no turn, no mark");
    let mut turn = None;
    m.pace(OPTIMISTIC_ATTEMPTS, &mut turn);
    assert!(m.turn_holder().is_some());
    let validating = m.validating(turn.as_ref());
    assert!(validating.is_some());
    assert!(m.turn_validating.load(Ordering::SeqCst));

    let (done_tx, done_rx) = mpsc::channel();
    let worker = Arc::clone(&m);
    std::thread::spawn(move || {
        let _ = done_tx.send(worker.register(&string_key("OTHER")));
    });
    // The timeout is a hang guard only.
    done_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(m.list_registered_keys(), ["OTHER"]);

    drop(validating);
    assert!(!m.turn_validating.load(Ordering::SeqCst));
    assert!(m.turn_holder().is_some(), "the turn is still held");
    drop(turn);
    assert!(m.turn_holder().is_none());
}

#[test]
fn the_validator_marker_is_cleared_when_a_validator_panics() {
    let key = ConfigKey::<String>::builder("P")
        .validate(|_| panic!("validator panicked"))
        .build()
        .unwrap();
    let m = lenient();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = m.register(&key);
        let _ = m.set(&key, "v".to_owned());
    }));
    assert!(outcome.is_err());
    assert!(!in_validator());
}

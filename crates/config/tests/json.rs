#![cfg(all(feature = "json", not(target_arch = "wasm32")))]
//! Tests of `ConfigManager` with `JsonProvider`, through the public API only.

mod common;

use crate::common::lenient;
use std::fs;
use std::sync::{Arc, Mutex};

use crate::common::TempDir;
use pawells_config::error::{ConfigError, ProviderError};
use pawells_config::json::JsonProvider;
use pawells_config::key::{ConfigKey, Section};
use pawells_config::manager::ConfigManager;
use pawells_config::provider::{SaveMode, ValidationWarning};

fn temp_dir() -> TempDir {
    TempDir::new("pawells-config-it-json")
}

trait TempDirExt {
    fn provider(&self, name: &str) -> JsonProvider;
}

impl TempDirExt for TempDir {
    fn provider(&self, name: &str) -> JsonProvider {
        JsonProvider::new("json")
            .with_path(self.join(name))
            .unwrap()
    }
}

/// Golden text of the fixture saved in `Template` mode: defaults, secret as `null`.
const TEMPLATE_GOLDEN: &str = "{\n\
\t\"DB\": {\n\
\t\t\"host\": \"localhost\",\n\
\t\t\"port\": 5432,\n\
\t\t\"password\": null\n\
\t},\n\
\t\"CACHE\": {\n\
\t\t\"ttl\": 1.5\n\
\t},\n\
\t\"VERSION\": \"1.0.0\",\n\
\t\"TAGS\": [\n\
\t\t\"a\",\n\
\t\t\"b\"\n\
\t]\n\
}";

/// Golden text of the fixture after overrides, saved in `Snapshot` mode.
const SNAPSHOT_GOLDEN: &str = "{\n\
\t\"DB\": {\n\
\t\t\"host\": \"db.internal\",\n\
\t\t\"port\": 5432,\n\
\t\t\"password\": \"s3cret\"\n\
\t},\n\
\t\"CACHE\": {\n\
\t\t\"ttl\": 1.5\n\
\t},\n\
\t\"VERSION\": \"2.0.0\",\n\
\t\"TAGS\": [\n\
\t\t\"x\",\n\
\t\t\"y z\"\n\
\t]\n\
}";

struct Fixture {
    manager: ConfigManager,
    host: ConfigKey<String>,
    port: ConfigKey<i64>,
    password: ConfigKey<String>,
    ttl: ConfigKey<f64>,
    version: ConfigKey<String>,
    tags: ConfigKey<Vec<String>>,
}

#[derive(Debug, PartialEq)]
struct Values {
    host: String,
    port: i64,
    password: String,
    ttl: f64,
    version: String,
    tags: Vec<String>,
}

impl Fixture {
    /// Registers the keys interleaved across sections: DB, CACHE, DB, DB, flat, flat.
    fn new() -> Self {
        let db = Section::new("db");
        let cache = Section::new("cache");
        let host = db
            .key::<String>("host")
            .default_value("localhost".to_owned())
            .description("Database host")
            .build()
            .unwrap();
        let ttl = cache.key::<f64>("ttl").default_value(1.5).build().unwrap();
        let port = db.key::<i64>("port").default_value(5432).build().unwrap();
        let password = db
            .key::<String>("password")
            .default_value("pw-default".to_owned())
            .secret()
            .build()
            .unwrap();
        let version = ConfigKey::<String>::builder("VERSION")
            .default_value("1.0.0".to_owned())
            .build()
            .unwrap();
        let tags = ConfigKey::<Vec<String>>::builder("TAGS")
            .default_value(vec!["a".to_owned(), "b".to_owned()])
            .build()
            .unwrap();
        let manager = lenient();
        manager.register(&host).unwrap();
        manager.register(&ttl).unwrap();
        manager.register(&port).unwrap();
        manager.register(&password).unwrap();
        manager.register(&version).unwrap();
        manager.register(&tags).unwrap();
        Self {
            manager,
            host,
            port,
            password,
            ttl,
            version,
            tags,
        }
    }

    fn override_values(&self) {
        let m = &self.manager;
        m.set(&self.host, "db.internal".to_owned()).unwrap();
        m.set(&self.password, "s3cret".to_owned()).unwrap();
        m.set(&self.version, "2.0.0".to_owned()).unwrap();
        m.set(&self.tags, vec!["x".to_owned(), "y z".to_owned()])
            .unwrap();
    }

    fn read(&self) -> Values {
        let m = &self.manager;
        Values {
            host: m.get(&self.host).unwrap(),
            port: m.get(&self.port).unwrap(),
            password: m.get(&self.password).unwrap(),
            ttl: m.get(&self.ttl).unwrap(),
            version: m.get(&self.version).unwrap(),
            tags: m.get(&self.tags).unwrap(),
        }
    }
}

#[test]
fn load_flattens_sections_into_section_field_keys() {
    let dir = temp_dir();
    fs::write(
        dir.join("config.json"),
        r#"{"DB":{"host":"h","port":6543,"extra":{"deep":1}},"VERSION":"3.0.0","TAGS":["q"]}"#,
    )
    .unwrap();
    let fixture = Fixture::new();
    fixture
        .manager
        .register_provider(&dir.provider("config.json"))
        .unwrap();
    let values = fixture.read();
    assert_eq!(values.host, "h");
    assert_eq!(values.port, 6543);
    assert_eq!(values.version, "3.0.0");
    assert_eq!(values.tags, ["q"]);
    // Not in the file: defaults stay.
    assert_eq!(values.ttl, 1.5);
    assert_eq!(values.password, "pw-default");
}

#[test]
fn override_tier_beats_json_values() {
    let dir = temp_dir();
    fs::write(dir.join("config.json"), r#"{"DB":{"host":"from-file"}}"#).unwrap();
    let fixture = Fixture::new();
    fixture
        .manager
        .register_provider(&dir.provider("config.json"))
        .unwrap();
    assert_eq!(fixture.manager.get(&fixture.host).unwrap(), "from-file");
    fixture
        .manager
        .set(&fixture.host, "override".to_owned())
        .unwrap();
    assert_eq!(fixture.manager.get(&fixture.host).unwrap(), "override");
}

#[test]
fn template_save_matches_the_golden_text() {
    let dir = temp_dir();
    let fixture = Fixture::new();
    // Overrides are not part of a template.
    fixture.override_values();
    let provider = dir.provider("template.json");
    fixture.manager.save(&provider, SaveMode::Template).unwrap();
    let written = fs::read_to_string(provider.path()).unwrap();
    assert_eq!(written, TEMPLATE_GOLDEN);
    assert!(!written.contains("pw-default"));
    assert!(!written.contains("s3cret"));
}

#[test]
fn snapshot_save_matches_the_golden_text() {
    let dir = temp_dir();
    let fixture = Fixture::new();
    fixture.override_values();
    let provider = dir.provider("snapshot.json");
    fixture.manager.save(&provider, SaveMode::Snapshot).unwrap();
    assert_eq!(
        fs::read_to_string(provider.path()).unwrap(),
        SNAPSHOT_GOLDEN
    );
}

#[test]
fn secrets_are_null_in_template_and_present_in_snapshot() {
    let dir = temp_dir();
    let fixture = Fixture::new();
    fixture.override_values();

    let template = dir.provider("template.json");
    fixture.manager.save(&template, SaveMode::Template).unwrap();
    let snapshot = dir.provider("snapshot.json");
    fixture.manager.save(&snapshot, SaveMode::Snapshot).unwrap();

    let template_text = fs::read_to_string(template.path()).unwrap();
    let snapshot_text = fs::read_to_string(snapshot.path()).unwrap();
    assert!(template_text.contains("\"password\": null"));
    assert!(snapshot_text.contains("\"password\": \"s3cret\""));
}

#[test]
fn snapshot_reload_round_trips_into_a_second_manager() {
    let dir = temp_dir();
    let first = Fixture::new();
    first.override_values();
    first.manager.set(&first.port, 7777).unwrap();
    first.manager.set(&first.ttl, 0.25).unwrap();
    let before = first.read();

    let provider = dir.provider("snapshot.json");
    first.manager.save(&provider, SaveMode::Snapshot).unwrap();

    let second = Fixture::new();
    second.manager.register_provider(&provider).unwrap();
    assert_eq!(second.read(), before);
}

#[test]
fn template_reload_keeps_defaults_and_skips_null_secret() {
    let dir = temp_dir();
    let first = Fixture::new();
    let provider = dir.provider("template.json");
    first.manager.save(&provider, SaveMode::Template).unwrap();

    let second = Fixture::new();
    let skipped = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&skipped);
    second
        .manager
        .set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
            sink.lock()
                .unwrap()
                .push(format!("{}@{}", w.key, w.provider));
        })));
    second.manager.register_provider(&provider).unwrap();
    assert_eq!(second.read(), first.read());
    // The null secret is not a string, so it is skipped and the default stays.
    assert_eq!(*skipped.lock().unwrap(), ["DB_password@json"]);
}

#[test]
fn missing_file_is_empty_unless_required() {
    let dir = temp_dir();
    let fixture = Fixture::new();
    fixture
        .manager
        .register_provider(&dir.provider("absent.json"))
        .unwrap();
    assert_eq!(fixture.read().host, "localhost");

    let required = dir.provider("absent.json").with_required(true);
    let err = fixture.manager.register_provider(&required).unwrap_err();
    assert_eq!(
        err,
        ConfigError::Provider(ProviderError::NotFound {
            path: dir.join("absent.json")
        })
    );
    // The failed load left the earlier state untouched.
    assert_eq!(fixture.read().host, "localhost");
}

#[test]
fn invalid_json_is_a_value_free_parse_error() {
    let dir = temp_dir();
    let sentinel = "s3cr3t-sentinel-value";
    fs::write(
        dir.join("bad.json"),
        format!("{{\n  \"A\": \"{sentinel}\" oops\n}}"),
    )
    .unwrap();
    let fixture = Fixture::new();
    let err = fixture
        .manager
        .register_provider(&dir.provider("bad.json"))
        .unwrap_err();
    assert!(matches!(
        err,
        ConfigError::Provider(ProviderError::Parse { line: 2, .. })
    ));
    assert!(!format!("{err}{err:?}").contains(sentinel));
}

#[test]
fn strict_fails_on_list_null_and_wrong_type_and_lenient_skips_them() {
    for (idx, content) in [
        r#"{"PORT":["1"]}"#,
        r#"{"PORT":null}"#,
        r#"{"PORT":"abc"}"#,
        r#"{"PORT":70000}"#,
        r#"{"PORT":true}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp_dir();
        fs::write(dir.join("c.json"), content).unwrap();
        let port = ConfigKey::<u16>::builder("PORT")
            .default_value(80)
            .build()
            .unwrap();

        let relaxed = lenient();
        relaxed.register(&port).unwrap();
        relaxed.register_provider(&dir.provider("c.json")).unwrap();
        assert_eq!(relaxed.get(&port).unwrap(), 80, "{idx}");

        let strict = ConfigManager::new();
        strict.register(&port).unwrap();
        assert!(
            matches!(
                strict.register_provider(&dir.provider("c.json")),
                Err(ConfigError::ProviderValue { ref key, ref provider, .. })
                    if key == "PORT" && provider == "json"
            ),
            "{idx}"
        );
        assert_eq!(strict.get(&port).unwrap(), 80, "{idx}");
    }
}

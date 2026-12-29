#![cfg(all(feature = "env", not(target_arch = "wasm32")))]
//! Tests of `ConfigManager` with `EnvProvider`, through the public API only.
//!
//! Process variables come from `EnvSource::Fixed`; nothing here touches the real environment.

mod common;

use crate::common::lenient;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::common::TempDir;
use pawells_config::env::{EnvPrecedence, EnvProvider, EnvSource};
use pawells_config::error::{ConfigError, ProviderError, ValidationKind};
use pawells_config::key::ConfigKey;
use pawells_config::manager::ConfigManager;
use pawells_config::memory::MemoryProvider;
use pawells_config::provider::{ConfigProvider, SaveMode, ValidationWarning};
use pawells_config::value::{ConfigValue, LenientBool};

fn temp_dir() -> TempDir {
    TempDir::new("pawells-config-it-env")
}

trait TempDirExt {
    fn write(&self, name: &str, content: &str) -> PathBuf;
}

impl TempDirExt for TempDir {
    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.join(name);
        fs::write(&path, content).unwrap();
        path
    }
}

fn fixed(pairs: &[(&str, &str)]) -> EnvSource {
    EnvSource::Fixed(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn env_provider(path: PathBuf, source: EnvSource) -> EnvProvider {
    EnvProvider::new("env")
        .with_path(path)
        .unwrap()
        .with_source(source)
        .with_precedence(EnvPrecedence::FileWins)
}

fn string_key(name: &str) -> ConfigKey<String> {
    ConfigKey::<String>::builder(name).build().unwrap()
}

#[test]
fn load_registers_typed_values_from_fixed_source() {
    let dir = temp_dir();
    let name = string_key("APP_NAME");
    let port = ConfigKey::<u16>::builder("APP_PORT").build().unwrap();
    let manager = lenient();
    manager.register(&name).unwrap();
    manager.register(&port).unwrap();
    let provider = env_provider(
        dir.join("absent.env"),
        fixed(&[("APP_NAME", "demo app"), ("APP_PORT", "8080")]),
    );
    manager.register_provider(&provider).unwrap();
    assert_eq!(manager.get(&name).unwrap(), "demo app");
    assert_eq!(manager.get(&port).unwrap(), 8080);
    assert_eq!(
        manager.get_value("APP_PORT").unwrap(),
        ConfigValue::Int(8080)
    );
}

#[test]
fn file_overrides_the_fixed_source() {
    let dir = temp_dir();
    let path = dir.write(".env", "# comment\nHOST=file-host\nPORT=\"9090\"\n");
    let host = string_key("HOST");
    let port = ConfigKey::<u16>::builder("PORT").build().unwrap();
    let only_env = string_key("ONLY_ENV");
    let manager = lenient();
    manager.register(&host).unwrap();
    manager.register(&port).unwrap();
    manager.register(&only_env).unwrap();
    let provider = env_provider(
        path,
        fixed(&[("HOST", "env-host"), ("PORT", "1111"), ("ONLY_ENV", "kept")]),
    );
    manager.register_provider(&provider).unwrap();
    assert_eq!(manager.get(&host).unwrap(), "file-host");
    assert_eq!(manager.get(&port).unwrap(), 9090);
    assert_eq!(manager.get(&only_env).unwrap(), "kept");
}

#[test]
fn override_tier_beats_provider_values() {
    let dir = temp_dir();
    let path = dir.write(".env", "LEVEL=info\n");
    let level = ConfigKey::<String>::builder("LEVEL")
        .default_value("warn".to_owned())
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&level).unwrap();
    manager
        .register_provider(&env_provider(path, fixed(&[("LEVEL", "debug")])))
        .unwrap();
    assert_eq!(manager.get(&level).unwrap(), "info");
    manager.set(&level, "trace".to_owned()).unwrap();
    assert_eq!(manager.get(&level).unwrap(), "trace");
}

#[test]
fn env_layers_over_a_memory_provider_per_key() {
    let dir = temp_dir();
    let shared = string_key("SHARED");
    let memory_only = string_key("MEMORY_ONLY");
    let manager = lenient();
    manager.register(&shared).unwrap();
    manager.register(&memory_only).unwrap();
    let memory = MemoryProvider::new("memory")
        .with("SHARED", ConfigValue::String("memory".to_owned()))
        .with("MEMORY_ONLY", ConfigValue::String("memory-only".to_owned()));
    manager.register_provider(&memory).unwrap();
    manager
        .register_provider(&env_provider(
            dir.join("absent.env"),
            fixed(&[("SHARED", "env")]),
        ))
        .unwrap();
    assert_eq!(manager.get(&shared).unwrap(), "env");
    assert_eq!(manager.get(&memory_only).unwrap(), "memory-only");
}

#[test]
fn template_save_blanks_secrets_and_writes_descriptions_as_comments() {
    let dir = temp_dir();
    let host = ConfigKey::<String>::builder("HOST")
        .default_value("local\"host".to_owned())
        .description("Host name")
        .build()
        .unwrap();
    let token = ConfigKey::<String>::builder("TOKEN")
        .default_value("default-token".to_owned())
        .description("API token")
        .secret()
        .build()
        .unwrap();
    let port = ConfigKey::<i64>::builder("PORT")
        .default_value(8080)
        .build()
        .unwrap();
    let hosts = ConfigKey::<Vec<String>>::builder("HOSTS")
        .default_value(vec!["a".to_owned(), "b".to_owned()])
        .build()
        .unwrap();
    let nothing = string_key("NOTHING");
    let manager = lenient();
    manager.register(&host).unwrap();
    manager.register(&token).unwrap();
    manager.register(&port).unwrap();
    manager.register(&hosts).unwrap();
    manager.register(&nothing).unwrap();
    manager.set(&port, 1).unwrap();

    let path = dir.join("template.env");
    let provider = env_provider(path.clone(), EnvSource::None);
    manager.save(&provider, SaveMode::Template).unwrap();

    let expected = "# Host name\n\
                    HOST=\"local\\\"host\"\n\
                    # API token\n\
                    TOKEN=\n\
                    PORT=\"8080\"\n\
                    HOSTS=\"[\\\"a\\\",\\\"b\\\"]\"\n\
                    NOTHING=";
    let written = fs::read_to_string(&path).unwrap();
    assert_eq!(written, expected);
    assert!(!written.contains("default-token"));
}

#[derive(Debug, PartialEq)]
struct Values {
    name: String,
    port: u16,
    ratio: f64,
    debug: bool,
    hosts: Vec<String>,
    ports: Vec<i64>,
    token: String,
}

struct Keys {
    name: ConfigKey<String>,
    port: ConfigKey<u16>,
    ratio: ConfigKey<f64>,
    debug: ConfigKey<bool>,
    hosts: ConfigKey<Vec<String>>,
    ports: ConfigKey<Vec<i64>>,
    token: ConfigKey<String>,
}

impl Keys {
    fn register_in(manager: &ConfigManager) -> Self {
        let keys = Self {
            name: string_key("SNAP_NAME"),
            port: ConfigKey::<u16>::builder("SNAP_PORT").build().unwrap(),
            ratio: ConfigKey::<f64>::builder("SNAP_RATIO").build().unwrap(),
            debug: ConfigKey::<bool>::builder("SNAP_DEBUG").build().unwrap(),
            hosts: ConfigKey::<Vec<String>>::builder("SNAP_HOSTS")
                .build()
                .unwrap(),
            ports: ConfigKey::<Vec<i64>>::builder("SNAP_PORTS")
                .build()
                .unwrap(),
            token: ConfigKey::<String>::builder("SNAP_TOKEN")
                .secret()
                .build()
                .unwrap(),
        };
        manager.register(&keys.name).unwrap();
        manager.register(&keys.port).unwrap();
        manager.register(&keys.ratio).unwrap();
        manager.register(&keys.debug).unwrap();
        manager.register(&keys.hosts).unwrap();
        manager.register(&keys.ports).unwrap();
        manager.register(&keys.token).unwrap();
        keys
    }

    fn read(&self, manager: &ConfigManager) -> Values {
        Values {
            name: manager.get(&self.name).unwrap(),
            port: manager.get(&self.port).unwrap(),
            ratio: manager.get(&self.ratio).unwrap(),
            debug: manager.get(&self.debug).unwrap(),
            hosts: manager.get(&self.hosts).unwrap(),
            ports: manager.get(&self.ports).unwrap(),
            token: manager.get(&self.token).unwrap(),
        }
    }
}

#[test]
fn snapshot_save_then_reload_in_a_second_manager_is_identical() {
    let dir = temp_dir();
    let first = lenient();
    let keys = Keys::register_in(&first);
    first
        .set(
            &keys.name,
            "hello \"quoted\" world # not a comment".to_owned(),
        )
        .unwrap();
    first.set(&keys.port, 8080).unwrap();
    first.set(&keys.ratio, 0.25).unwrap();
    first.set(&keys.debug, true).unwrap();
    first
        .set(&keys.hosts, vec!["a".to_owned(), "b c".to_owned()])
        .unwrap();
    first.set(&keys.ports, vec![1, 2, 3]).unwrap();
    first.set(&keys.token, "tok\\en".to_owned()).unwrap();
    let before = keys.read(&first);

    let path = dir.join("snapshot.env");
    first
        .save(
            &env_provider(path.clone(), EnvSource::None),
            SaveMode::Snapshot,
        )
        .unwrap();
    // A secret is written in a snapshot.
    assert!(fs::read_to_string(&path).unwrap().contains("SNAP_TOKEN="));

    let second = lenient();
    let second_keys = Keys::register_in(&second);
    second
        .register_provider(&env_provider(path, EnvSource::None))
        .unwrap();
    assert_eq!(second_keys.read(&second), before);
}

#[test]
fn numbers_parse_leniently_from_env_text() {
    let dir = temp_dir();
    let port = ConfigKey::<u16>::builder("PORT").build().unwrap();
    let count = ConfigKey::<i32>::builder("COUNT").build().unwrap();
    let big = ConfigKey::<i64>::builder("BIG").build().unwrap();
    let ratio = ConfigKey::<f64>::builder("RATIO").build().unwrap();
    let whole = ConfigKey::<f64>::builder("WHOLE").build().unwrap();
    let too_big = ConfigKey::<u16>::builder("TOO_BIG").build().unwrap();
    let manager = lenient();
    manager.register(&port).unwrap();
    manager.register(&count).unwrap();
    manager.register(&big).unwrap();
    manager.register(&ratio).unwrap();
    manager.register(&whole).unwrap();
    manager.register(&too_big).unwrap();
    let provider = env_provider(
        dir.join("absent.env"),
        fixed(&[
            ("PORT", "8080"),
            ("COUNT", "-3"),
            ("BIG", "9007199254740993"),
            ("RATIO", "0.5"),
            ("WHOLE", "3"),
            ("TOO_BIG", "70000"),
        ]),
    );
    let skipped = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&skipped);
    manager.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
        sink.lock().unwrap().push(w.key.clone());
    })));
    manager.register_provider(&provider).unwrap();

    assert_eq!(manager.get(&port).unwrap(), 8080);
    assert_eq!(manager.get(&count).unwrap(), -3);
    assert_eq!(manager.get(&big).unwrap(), 9_007_199_254_740_993);
    assert_eq!(manager.get(&ratio).unwrap(), 0.5);
    assert_eq!(manager.get(&whole).unwrap(), 3.0);
    // 70000 does not fit u16: the provider value is skipped and reported.
    assert_eq!(*skipped.lock().unwrap(), ["TOO_BIG"]);
    assert_eq!(
        manager.get(&too_big).unwrap_err(),
        ConfigError::NotSet {
            key: "TOO_BIG".to_owned()
        }
    );
}

#[test]
fn strict_bool_rejects_what_lenient_bool_accepts() {
    let dir = temp_dir();
    let strict_true = ConfigKey::<bool>::builder("STRICT_TRUE").build().unwrap();
    let strict_one = ConfigKey::<bool>::builder("STRICT_ONE").build().unwrap();
    let strict_upper = ConfigKey::<bool>::builder("STRICT_UPPER").build().unwrap();
    let lenient_one = ConfigKey::<LenientBool>::builder("LENIENT_ONE")
        .build()
        .unwrap();
    let lenient_zero = ConfigKey::<LenientBool>::builder("LENIENT_ZERO")
        .build()
        .unwrap();
    let lenient_upper = ConfigKey::<LenientBool>::builder("LENIENT_UPPER")
        .build()
        .unwrap();
    let lenient_yes = ConfigKey::<LenientBool>::builder("LENIENT_YES")
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&strict_true).unwrap();
    manager.register(&strict_one).unwrap();
    manager.register(&strict_upper).unwrap();
    manager.register(&lenient_one).unwrap();
    manager.register(&lenient_zero).unwrap();
    manager.register(&lenient_upper).unwrap();
    manager.register(&lenient_yes).unwrap();
    let provider = env_provider(
        dir.join("absent.env"),
        fixed(&[
            ("STRICT_TRUE", "true"),
            ("STRICT_ONE", "1"),
            ("STRICT_UPPER", "TRUE"),
            ("LENIENT_ONE", "1"),
            ("LENIENT_ZERO", "0"),
            ("LENIENT_UPPER", "TRUE"),
            ("LENIENT_YES", "yes"),
        ]),
    );
    manager.register_provider(&provider).unwrap();

    assert!(manager.get(&strict_true).unwrap());
    assert!(matches!(
        manager.get(&strict_one).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    assert!(matches!(
        manager.get(&strict_upper).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
    assert_eq!(manager.get(&lenient_one).unwrap(), LenientBool(true));
    assert_eq!(manager.get(&lenient_zero).unwrap(), LenientBool(false));
    assert_eq!(manager.get(&lenient_upper).unwrap(), LenientBool(true));
    assert!(matches!(
        manager.get(&lenient_yes).unwrap_err(),
        ConfigError::NotSet { .. }
    ));
}

#[test]
fn lists_parse_from_env_text() {
    let dir = temp_dir();
    let hosts = ConfigKey::<Vec<String>>::builder("HOSTS").build().unwrap();
    let ports = ConfigKey::<Vec<i64>>::builder("PORTS").build().unwrap();
    let ratios = ConfigKey::<Vec<f64>>::builder("RATIOS").build().unwrap();
    let flags = ConfigKey::<Vec<bool>>::builder("FLAGS").build().unwrap();
    let empty = ConfigKey::<Vec<i64>>::builder("EMPTY").build().unwrap();
    let manager = lenient();
    manager.register(&hosts).unwrap();
    manager.register(&ports).unwrap();
    manager.register(&ratios).unwrap();
    manager.register(&flags).unwrap();
    manager.register(&empty).unwrap();
    let path = dir.write(".env", "FLAGS='[true,false,true]'\nEMPTY=[]\n");
    let provider = env_provider(
        path,
        fixed(&[
            ("HOSTS", "[\"a\",\"b\"]"),
            ("PORTS", "[1,2,3]"),
            ("RATIOS", "[0.5,1.5]"),
        ]),
    );
    manager.register_provider(&provider).unwrap();

    assert_eq!(manager.get(&hosts).unwrap(), ["a", "b"]);
    assert_eq!(manager.get(&ports).unwrap(), [1, 2, 3]);
    assert_eq!(manager.get(&ratios).unwrap(), [0.5, 1.5]);
    assert_eq!(manager.get(&flags).unwrap(), [true, false, true]);
    assert_eq!(manager.get(&empty).unwrap(), Vec::<i64>::new());
}

#[test]
fn constructor_rejects_parent_directory_paths() {
    assert!(matches!(
        EnvProvider::new("env").with_path("a/../b.env"),
        Err(ProviderError::PathTraversal { .. })
    ));
}

#[test]
fn strict_fails_on_non_numeric_env_text_and_lenient_skips_it() {
    let dir = temp_dir();
    let port = ConfigKey::<u16>::builder("APP_PORT")
        .default_value(80)
        .build()
        .unwrap();
    let provider = env_provider(
        dir.join("absent.env"),
        fixed(&[("APP_PORT", "not-a-number")]),
    );

    let relaxed = lenient();
    relaxed.register(&port).unwrap();
    relaxed.register_provider(&provider).unwrap();
    assert_eq!(relaxed.get(&port).unwrap(), 80);

    let strict = ConfigManager::new();
    strict.register(&port).unwrap();
    assert!(matches!(
        strict.register_provider(&provider),
        Err(ConfigError::ProviderValue { key, provider, .. }) if key == "APP_PORT" && provider == "env"
    ));
    assert_eq!(strict.get(&port).unwrap(), 80);
}

mod secret_files {
    use std::path::Path;

    use super::*;

    const SENTINEL: &str = "s3cr3t-file-sentinel";
    const PLAIN: &str = "plain-sentinel-value";

    fn secret_provider(dir: &TempDir, pairs: &[(&str, &str)]) -> EnvProvider {
        env_provider(dir.join("absent.env"), fixed(pairs))
            .with_secret_file_suffix("_FILE")
            .unwrap()
            .with_secret_keys(["DB_PASSWORD"])
    }

    fn pointer(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    fn load_err(provider: &EnvProvider) -> ProviderError {
        use pawells_config::provider::ConfigProvider;
        provider.load().unwrap_err()
    }

    fn load(provider: &EnvProvider) -> BTreeMap<String, ConfigValue> {
        use pawells_config::provider::ConfigProvider;
        provider.load().unwrap()
    }

    fn assert_value_free(err: &ProviderError) {
        for text in [err.to_string(), format!("{err:?}")] {
            assert!(!text.contains(SENTINEL), "{text}");
            assert!(!text.contains(PLAIN), "{text}");
        }
    }

    #[test]
    fn pointer_wins_over_plain_value_and_is_trimmed() {
        let dir = temp_dir();
        let file = dir.write("pw", &format!("  {SENTINEL}\n"));
        let p = secret_provider(
            &dir,
            &[
                ("DB_PASSWORD", PLAIN),
                ("DB_PASSWORD_FILE", &pointer(&file)),
            ],
        );
        let loaded = load(&p);
        assert_eq!(
            loaded.get("DB_PASSWORD"),
            Some(&ConfigValue::String(SENTINEL.to_owned()))
        );
        assert!(!loaded.contains_key("DB_PASSWORD_FILE"));
        assert_eq!(loaded.len(), 1);
    }

    fn file_pointer_provider(dir: &TempDir, source: EnvSource) -> EnvProvider {
        let file = dir.write("pw", "from-file");
        let env = dir.write(
            ".env",
            &format!(
                "DB_PASSWORD_FILE=\"{}\"\nAPI_KEY_FILE=kept\n",
                pointer(&file)
            ),
        );
        env_provider(env, source)
            .with_secret_file_suffix("_FILE")
            .unwrap()
            .with_secret_keys(["DB_PASSWORD"])
    }

    #[test]
    fn pointer_from_the_env_file_is_ignored_by_default() {
        let dir = temp_dir();
        let p = file_pointer_provider(&dir, EnvSource::None);
        let loaded = load(&p);
        assert!(!loaded.contains_key("DB_PASSWORD"));
        assert!(!loaded.contains_key("DB_PASSWORD_FILE"));
        // A pointer of a key that is not named stays an ordinary variable.
        assert_eq!(
            loaded.get("API_KEY_FILE"),
            Some(&ConfigValue::String("kept".to_owned()))
        );
    }

    #[test]
    fn pointer_from_the_env_file_is_resolved_with_the_opt_in() {
        let dir = temp_dir();
        let p = file_pointer_provider(&dir, EnvSource::None).allow_secret_pointers_from_file();
        assert_eq!(
            load(&p).get("DB_PASSWORD"),
            Some(&ConfigValue::String("from-file".to_owned()))
        );
    }

    #[test]
    fn source_pointer_is_used_when_the_file_pointer_is_ignored() {
        let dir = temp_dir();
        let from_source = dir.write("source-pw", "from-source");
        let p = file_pointer_provider(&dir, fixed(&[("DB_PASSWORD_FILE", &pointer(&from_source))]));
        assert_eq!(
            load(&p).get("DB_PASSWORD"),
            Some(&ConfigValue::String("from-source".to_owned()))
        );
    }

    #[test]
    fn secret_dir_loads_absolute_and_relative_pointers_inside_it() {
        let dir = temp_dir();
        let file = dir.write("pw", SENTINEL);
        for given in [pointer(&file), "pw".to_owned()] {
            let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &given)])
                .with_secret_dir(dir.path())
                .unwrap();
            assert_eq!(
                load(&p).get("DB_PASSWORD"),
                Some(&ConfigValue::String(SENTINEL.to_owned())),
                "{given}"
            );
        }
    }

    #[test]
    fn secret_dir_rejects_a_pointer_outside_it_without_content() {
        let dir = temp_dir();
        let root = dir.join("secrets");
        fs::create_dir(&root).unwrap();
        let outside = dir.write("outside", SENTINEL);
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&outside))])
            .with_secret_dir(&root)
            .unwrap();
        let err = load_err(&p);
        assert_eq!(
            err,
            ProviderError::SecretFile {
                variable: "DB_PASSWORD_FILE".to_owned(),
                kind: std::io::ErrorKind::PermissionDenied,
            }
        );
        assert_value_free(&err);
        assert!(!err.to_string().contains(&pointer(&outside)));
    }

    #[test]
    fn secret_dir_rejects_parent_components_and_bad_roots() {
        let dir = temp_dir();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", "sub/../pw")])
            .with_secret_dir(dir.path())
            .unwrap();
        assert!(matches!(
            load_err(&p),
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::InvalidInput,
                ..
            }
        ));
        for bad in ["", "a/../b"] {
            assert!(matches!(
                EnvProvider::new("env").with_secret_dir(bad),
                Err(ProviderError::PathTraversal { .. })
            ));
        }
        let missing = secret_provider(&dir, &[("DB_PASSWORD_FILE", "pw")])
            .with_secret_dir(dir.join("absent"))
            .unwrap();
        assert!(matches!(
            load_err(&missing),
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::NotFound,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn secret_dir_rejects_a_symlinked_parent_that_leads_outside() {
        let dir = temp_dir();
        let root = dir.join("secrets");
        fs::create_dir(&root).unwrap();
        let elsewhere = dir.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("pw"), SENTINEL).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", "link/pw")])
            .with_secret_dir(&root)
            .unwrap();
        let err = load_err(&p);
        assert!(matches!(
            err,
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::PermissionDenied,
                ..
            }
        ));
        assert_value_free(&err);
    }

    #[test]
    fn secret_is_never_typed() {
        let dir = temp_dir();
        let file = dir.write("pw", "007\n");
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&file))]);
        assert_eq!(
            load(&p).get("DB_PASSWORD"),
            Some(&ConfigValue::String("007".to_owned()))
        );
        let file = dir.write("flag", "true");
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&file))]);
        assert_eq!(
            load(&p).get("DB_PASSWORD"),
            Some(&ConfigValue::String("true".to_owned()))
        );
    }

    #[test]
    fn empty_file_hides_the_plain_value() {
        let dir = temp_dir();
        let file = dir.write("pw", " \n\t");
        let p = secret_provider(
            &dir,
            &[
                ("DB_PASSWORD", PLAIN),
                ("DB_PASSWORD_FILE", &pointer(&file)),
            ],
        );
        assert!(load(&p).is_empty());
    }

    #[test]
    fn unnamed_keys_and_plain_variables_are_untouched() {
        let dir = temp_dir();
        let p = secret_provider(
            &dir,
            &[
                ("API_KEY_FILE", "/does/not/matter"),
                ("DB_PASSWORD", "kept"),
                ("PORT", "8080"),
            ],
        );
        let loaded = load(&p);
        assert_eq!(
            loaded.get("API_KEY_FILE"),
            Some(&ConfigValue::String("/does/not/matter".to_owned()))
        );
        assert_eq!(
            loaded.get("DB_PASSWORD"),
            Some(&ConfigValue::String("kept".to_owned()))
        );
        assert_eq!(loaded.get("PORT"), Some(&ConfigValue::Int(8080)));
    }

    #[test]
    fn without_both_builders_nothing_resolves() {
        let dir = temp_dir();
        let vars = [("DB_PASSWORD_FILE", "/does/not/matter")];
        let suffix_only = env_provider(dir.join("absent.env"), fixed(&vars))
            .with_secret_file_suffix("_FILE")
            .unwrap();
        assert!(load(&suffix_only).contains_key("DB_PASSWORD_FILE"));
        let keys_only =
            env_provider(dir.join("absent.env"), fixed(&vars)).with_secret_keys(["DB_PASSWORD"]);
        assert!(load(&keys_only).contains_key("DB_PASSWORD_FILE"));
    }

    #[test]
    fn empty_pointer_is_dropped_and_leaves_the_plain_value() {
        let dir = temp_dir();
        let p = secret_provider(&dir, &[("DB_PASSWORD", "kept"), ("DB_PASSWORD_FILE", "")]);
        let loaded = load(&p);
        assert_eq!(loaded.len(), 1);
        assert!(loaded.contains_key("DB_PASSWORD"));
    }

    #[test]
    fn suffix_is_validated() {
        for bad in ["", "-FILE", "_FILE ", "_Fïle"] {
            assert!(matches!(
                EnvProvider::new("env").with_secret_file_suffix(bad),
                Err(ProviderError::InvalidKey { .. })
            ));
        }
        assert!(
            EnvProvider::new("env")
                .with_secret_file_suffix("__path_2")
                .is_ok()
        );
    }

    #[test]
    fn missing_file_names_the_variable_only() {
        let dir = temp_dir();
        let missing = dir.join("nope");
        let p = secret_provider(
            &dir,
            &[
                ("DB_PASSWORD", PLAIN),
                ("DB_PASSWORD_FILE", &pointer(&missing)),
            ],
        );
        let err = load_err(&p);
        assert_eq!(
            err,
            ProviderError::SecretFile {
                variable: "DB_PASSWORD_FILE".to_owned(),
                kind: std::io::ErrorKind::NotFound,
            }
        );
        let text = err.to_string();
        assert!(text.contains("DB_PASSWORD_FILE"), "{text}");
        assert!(!text.contains(&pointer(&missing)), "{text}");
        assert!(!format!("{err:?}").contains(&pointer(&missing)));
        assert_value_free(&err);
    }

    #[test]
    fn secret_put_in_the_pointer_by_mistake_never_reaches_the_error() {
        let dir = temp_dir();
        let sentinel = "hunter2-sentinel";
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", sentinel)]);
        let err = load_err(&p);
        assert!(matches!(
            &err,
            ProviderError::SecretFile { variable, kind: std::io::ErrorKind::NotFound }
                if variable == "DB_PASSWORD_FILE"
        ));
        assert!(!err.to_string().contains(sentinel), "{err}");
        assert!(!format!("{err:?}").contains(sentinel), "{err:?}");
    }

    #[test]
    fn directory_is_an_error() {
        let dir = temp_dir();
        let sub = dir.join("sub");
        fs::create_dir(&sub).unwrap();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&sub))]);
        let err = load_err(&p);
        assert!(matches!(
            &err,
            ProviderError::SecretFile { variable, kind: std::io::ErrorKind::InvalidInput, .. }
                if variable == "DB_PASSWORD_FILE"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_rejected() {
        let dir = temp_dir();
        let target = dir.write("real", SENTINEL);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&link))]);
        let err = load_err(&p);
        assert!(matches!(
            &err,
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::PermissionDenied,
                ..
            }
        ));
        assert_value_free(&err);
    }

    #[test]
    fn parent_dir_is_rejected() {
        let dir = temp_dir();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", "../secret")]);
        assert!(matches!(
            load_err(&p),
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::InvalidInput,
                ..
            }
        ));
    }

    #[test]
    fn oversize_file_is_rejected() {
        let dir = temp_dir();
        let file = dir.join("big");
        let big = fs::File::create(&file).unwrap();
        big.set_len(10 * 1024 * 1024 + 1).unwrap();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&file))]);
        assert!(matches!(
            load_err(&p),
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::InvalidData,
                ..
            }
        ));
    }

    #[test]
    fn invalid_utf8_is_rejected_without_content() {
        let dir = temp_dir();
        let file = dir.join("bin");
        let mut bytes = SENTINEL.as_bytes().to_vec();
        bytes.push(0xff);
        fs::write(&file, bytes).unwrap();
        let p = secret_provider(&dir, &[("DB_PASSWORD_FILE", &pointer(&file))]);
        let err = load_err(&p);
        assert!(matches!(
            &err,
            ProviderError::SecretFile {
                kind: std::io::ErrorKind::InvalidData,
                ..
            }
        ));
        assert_value_free(&err);
    }

    #[test]
    fn debug_never_prints_values() {
        let dir = temp_dir();
        let file = dir.write("pw", SENTINEL);
        let p = secret_provider(
            &dir,
            &[
                ("DB_PASSWORD", PLAIN),
                ("DB_PASSWORD_FILE", &pointer(&file)),
            ],
        );
        let _ = load(&p);
        let text = format!("{p:?}");
        assert!(!text.contains(SENTINEL) && !text.contains(PLAIN), "{text}");
    }
}

mod modes {
    use pawells_config::provider::ConfigProvider;

    use super::*;

    fn text(value: &str) -> ConfigValue {
        ConfigValue::String(value.to_owned())
    }

    #[test]
    fn environment_only_ignores_a_real_env_file_at_the_path() {
        let dir = temp_dir();
        let env = dir.write(".env", "A=file\nB=file\n");
        let p = env_provider(env.clone(), fixed(&[("A", "env")])).environment_only();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("A"), Some(&text("env")));
        // The path is still the save target.
        let before = fs::read_to_string(&env).unwrap();
        assert_eq!(before, "A=file\nB=file\n");
    }

    #[test]
    fn environment_only_ignores_an_unreadable_path() {
        let dir = temp_dir();
        // A directory at the path would fail a normal load.
        fs::create_dir_all(dir.join("dir.env")).unwrap();
        let normal = env_provider(dir.join("dir.env"), fixed(&[("A", "1")]));
        assert!(normal.load().is_err());
        let only = normal.environment_only();
        assert_eq!(only.load().unwrap().get("A"), Some(&ConfigValue::Int(1)));
    }

    #[test]
    fn environment_only_default_path_loads_only_the_source() {
        let p = EnvProvider::new("env")
            .with_source(fixed(&[("ONLY_X", "1")]))
            .environment_only();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
    }

    #[test]
    fn raw_strings_keep_text_and_typed_keys_still_convert() {
        let dir = temp_dir();
        let p = env_provider(
            dir.join("absent.env"),
            fixed(&[("PORT", "007"), ("FLAG", "true"), ("LIST", "[1,2]")]),
        )
        .raw_strings();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.get("PORT"), Some(&text("007")));
        assert_eq!(loaded.get("FLAG"), Some(&text("true")));
        assert_eq!(loaded.get("LIST"), Some(&text("[1,2]")));

        let port = ConfigKey::<i64>::builder("PORT").build().unwrap();
        let flag = ConfigKey::<bool>::builder("FLAG").build().unwrap();
        let manager = lenient();
        manager.register(&port).unwrap();
        manager.register(&flag).unwrap();
        manager.register_provider(&p).unwrap();
        assert_eq!(manager.get(&port).unwrap(), 7);
        assert!(manager.get(&flag).unwrap());
    }

    #[test]
    fn trim_values_trims_and_hides_empty_values() {
        let dir = temp_dir();
        let p = env_provider(
            dir.join("absent.env"),
            fixed(&[("A", "  8080 \n"), ("B", "   "), ("C", "")]),
        )
        .trim_values();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("A"), Some(&ConfigValue::Int(8080)));
    }

    #[test]
    fn trim_values_applies_to_the_env_file() {
        let dir = temp_dir();
        let env = dir.write(".env", "A=\"  x  \"\nB=\" \"\n");
        let p = env_provider(env, EnvSource::None).trim_values();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("A"), Some(&text("x")));
    }

    #[test]
    fn all_three_compose_with_each_other() {
        let dir = temp_dir();
        let env = dir.write(".env", "FILE_ONLY=1\n");
        let p = env_provider(env, fixed(&[("N", " 007 "), ("E", " "), ("T", " true")]))
            .environment_only()
            .raw_strings()
            .trim_values();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.get("N"), Some(&text("007")));
        assert_eq!(loaded.get("T"), Some(&text("true")));
    }

    mod precedence {
        use super::*;

        fn provider(dir: &TempDir, file: &str, pairs: &[(&str, &str)]) -> EnvProvider {
            env_provider(dir.write(".env", file), fixed(pairs))
        }

        #[test]
        fn environment_wins_by_default() {
            let dir = temp_dir();
            let p = EnvProvider::new("env")
                .with_path(dir.write(".env", "HOST=file\n"))
                .unwrap()
                .with_source(fixed(&[("HOST", "env")]));
            assert_eq!(p.load().unwrap().get("HOST"), Some(&text("env")));
            let explicit = p.with_precedence(EnvPrecedence::FileWins);
            assert_eq!(explicit.load().unwrap().get("HOST"), Some(&text("file")));
            assert_eq!(EnvPrecedence::default(), EnvPrecedence::EnvironmentWins);
        }

        #[test]
        fn environment_wins_keeps_the_source_and_adds_file_only_keys() {
            let dir = temp_dir();
            let p = provider(
                &dir,
                "HOST=file\nFILE_ONLY=1\n",
                &[("HOST", "env"), ("ENV_ONLY", "x")],
            )
            .with_precedence(EnvPrecedence::EnvironmentWins);
            let loaded = p.load().unwrap();
            assert_eq!(loaded.get("HOST"), Some(&text("env")));
            assert_eq!(loaded.get("FILE_ONLY"), Some(&ConfigValue::Int(1)));
            assert_eq!(loaded.get("ENV_ONLY"), Some(&text("x")));
            assert_eq!(loaded.len(), 3);
        }

        #[test]
        fn environment_wins_picks_the_source_secret_pointer() {
            let dir = temp_dir();
            let from_source = dir.write("source-pw", "from-source");
            let from_file = dir.write("file-pw", "from-file");
            let p = provider(
                &dir,
                &format!("DB_PASSWORD_FILE=\"{}\"\n", from_file.to_str().unwrap()),
                &[("DB_PASSWORD_FILE", from_source.to_str().unwrap())],
            )
            .with_secret_file_suffix("_FILE")
            .unwrap()
            .with_secret_keys(["DB_PASSWORD"])
            .allow_secret_pointers_from_file();
            let env_wins = p.clone().with_precedence(EnvPrecedence::EnvironmentWins);
            assert_eq!(
                env_wins.load().unwrap().get("DB_PASSWORD"),
                Some(&text("from-source"))
            );
            assert_eq!(
                p.load().unwrap().get("DB_PASSWORD"),
                Some(&text("from-file"))
            );
        }

        #[test]
        fn environment_only_is_unaffected() {
            let dir = temp_dir();
            for precedence in [EnvPrecedence::FileWins, EnvPrecedence::EnvironmentWins] {
                let p = provider(&dir, "HOST=file\nFILE_ONLY=1\n", &[("HOST", "env")])
                    .with_precedence(precedence)
                    .environment_only();
                let loaded = p.load().unwrap();
                assert_eq!(loaded.len(), 1);
                assert_eq!(loaded.get("HOST"), Some(&text("env")));
            }
        }
    }

    mod with_secret_files {
        use super::*;

        const SECRET: &str = "007";

        fn provider(dir: &TempDir, pairs: &[(&str, &str)]) -> EnvProvider {
            env_provider(dir.join("absent.env"), fixed(pairs))
                .with_secret_file_suffix("_FILE")
                .unwrap()
                .with_secret_keys(["DB_PASSWORD"])
        }

        #[test]
        fn resolved_secret_stays_text_in_every_mode() {
            let dir = temp_dir();
            let file = dir.write("pw", &format!(" {SECRET}\n"));
            let pointer = file.to_str().unwrap().to_owned();
            for raw in [false, true] {
                let mut p = provider(&dir, &[("DB_PASSWORD_FILE", &pointer), ("PORT", "42")])
                    .environment_only()
                    .trim_values();
                if raw {
                    p = p.raw_strings();
                }
                let loaded = p.load().unwrap();
                assert_eq!(loaded.get("DB_PASSWORD"), Some(&text(SECRET)));
                assert_eq!(
                    loaded.get("PORT"),
                    Some(&if raw {
                        text("42")
                    } else {
                        ConfigValue::Int(42)
                    })
                );
                assert!(!loaded.contains_key("DB_PASSWORD_FILE"));
            }
        }

        #[test]
        fn trimmed_values_apply_to_the_plain_variable() {
            let dir = temp_dir();
            let p = provider(&dir, &[("DB_PASSWORD", "  plain \n")]).trim_values();
            assert_eq!(p.load().unwrap().get("DB_PASSWORD"), Some(&text("plain")));
        }

        #[test]
        fn empty_trimmed_secret_file_hides_the_plain_variable() {
            let dir = temp_dir();
            let file = dir.write("pw", " \n\t");
            let pointer = file.to_str().unwrap().to_owned();
            let p = provider(
                &dir,
                &[("DB_PASSWORD", "plain"), ("DB_PASSWORD_FILE", &pointer)],
            )
            .trim_values()
            .raw_strings();
            assert!(p.load().unwrap().is_empty());
        }

        #[test]
        fn blank_pointer_is_dropped_by_trim_and_leaves_the_plain_value() {
            let dir = temp_dir();
            let p = provider(
                &dir,
                &[("DB_PASSWORD", " kept "), ("DB_PASSWORD_FILE", "  ")],
            )
            .trim_values();
            let loaded = p.load().unwrap();
            assert_eq!(loaded.len(), 1);
            assert_eq!(loaded.get("DB_PASSWORD"), Some(&text("kept")));
        }
    }
}

mod original_text {
    use super::*;

    /// Values that best-effort typing turns into something other than the text.
    const LOOKALIKES: [(&str, &str); 7] = [
        ("ADMIN_PASSWORD", "123456"),
        ("FLAG_TEXT", "true"),
        ("NULL_TEXT", "null"),
        ("ZERO_PADDED", "007"),
        ("PRICE", "1.50"),
        ("QUOTED", "\"x\""),
        ("LIST_TEXT", "[1,2]"),
    ];

    fn provider() -> EnvProvider {
        EnvProvider::new("env")
            .with_source(fixed(&LOOKALIKES))
            .environment_only()
    }

    fn recorder(manager: &ConfigManager) -> Arc<Mutex<Vec<String>>> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        manager.set_validation_warning_handler(Some(Box::new(move |w: &ValidationWarning| {
            sink.lock().unwrap().push(w.key.clone());
        })));
        log
    }

    /// The text a `String` key receives; a quoted value is valid JSON text,
    /// so typing already makes it the string `x` and no recovery happens.
    fn expected(name: &str, text: &str) -> String {
        if name == "QUOTED" {
            "x".to_owned()
        } else {
            text.to_owned()
        }
    }

    #[test]
    fn string_keys_registered_first_receive_the_exact_text() {
        let manager = lenient();
        let log = recorder(&manager);
        let keys: Vec<ConfigKey<String>> = LOOKALIKES
            .iter()
            .map(|(name, _)| {
                ConfigKey::<String>::builder(*name)
                    .default_value("dev-default".to_owned())
                    .build()
                    .unwrap()
            })
            .collect();
        for key in &keys {
            manager.register(key).unwrap();
        }
        manager.register_provider(&provider()).unwrap();
        for (key, (name, text)) in keys.iter().zip(LOOKALIKES) {
            assert_eq!(manager.get(key).unwrap(), expected(name, text), "{name}");
        }
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn string_keys_registered_later_receive_the_exact_text() {
        let manager = lenient();
        let log = recorder(&manager);
        manager.register_provider(&provider()).unwrap();
        for (name, text) in LOOKALIKES {
            let key = ConfigKey::<String>::builder(name).secret().build().unwrap();
            manager.register(&key).unwrap();
            assert_eq!(manager.get(&key).unwrap(), expected(name, text), "{name}");
        }
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn strict_mode_accepts_the_text_for_a_string_key() {
        let manager = lenient();
        manager.set_strict(true);
        let password = string_key("ADMIN_PASSWORD");
        manager.register(&password).unwrap();
        manager.register_provider(&provider()).unwrap();
        assert_eq!(manager.get(&password).unwrap(), "123456");
    }

    #[test]
    fn typed_keys_still_convert_as_before() {
        let manager = lenient();
        let log = recorder(&manager);
        let password = ConfigKey::<i64>::builder("ADMIN_PASSWORD").build().unwrap();
        let flag = ConfigKey::<bool>::builder("FLAG_TEXT").build().unwrap();
        let null = ConfigKey::<Option<i64>>::builder("NULL_TEXT")
            .build()
            .unwrap();
        let padded = ConfigKey::<u8>::builder("ZERO_PADDED").build().unwrap();
        let price = ConfigKey::<f64>::builder("PRICE").build().unwrap();
        let list = ConfigKey::<Vec<i64>>::builder("LIST_TEXT").build().unwrap();
        manager.register(&password).unwrap();
        manager.register(&flag).unwrap();
        manager.register(&null).unwrap();
        manager.register(&padded).unwrap();
        manager.register(&price).unwrap();
        manager.register(&list).unwrap();
        manager.register_provider(&provider()).unwrap();
        assert_eq!(manager.get(&password).unwrap(), 123_456);
        assert!(manager.get(&flag).unwrap());
        assert_eq!(manager.get(&null).unwrap(), None);
        assert_eq!(manager.get(&padded).unwrap(), 7);
        assert_eq!(manager.get(&price).unwrap(), 1.5);
        assert_eq!(manager.get(&list).unwrap(), [1, 2]);
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn text_that_fails_too_still_warns_and_keeps_the_default() {
        let manager = lenient();
        let log = recorder(&manager);
        let short = ConfigKey::<String>::builder("ADMIN_PASSWORD")
            .default_value("dev-default".to_owned())
            .validate(|value: &String| {
                if value.len() >= 8 {
                    Ok(())
                } else {
                    Err("too short".to_owned())
                }
            })
            .build()
            .unwrap();
        manager.register(&short).unwrap();
        manager.register_provider(&provider()).unwrap();
        assert_eq!(manager.get(&short).unwrap(), "dev-default");
        assert_eq!(*log.lock().unwrap(), ["ADMIN_PASSWORD"]);
    }

    /// Values whose typed form an `f64` key rejects as out of range; the text
    /// parses as an `f64` only by rounding, so it must not be retried.
    const UNROUNDABLE: [&str; 2] = ["9007199254740993", "18446744073709551615"];

    fn unroundable(value: &str) -> EnvProvider {
        EnvProvider::new("env")
            .with_source(fixed(&[("RATIO", value)]))
            .environment_only()
    }

    fn ratio_key() -> ConfigKey<f64> {
        ConfigKey::<f64>::builder("RATIO")
            .default_value(0.5)
            .build()
            .unwrap()
    }

    #[test]
    fn out_of_range_number_is_not_rounded_through_its_text_lenient() {
        for value in UNROUNDABLE {
            let manager = lenient();
            let log = recorder(&manager);
            let ratio = ratio_key();
            manager.register(&ratio).unwrap();
            manager.register_provider(&unroundable(value)).unwrap();
            assert_eq!(manager.get(&ratio).unwrap(), 0.5, "{value}");
            assert_eq!(*log.lock().unwrap(), ["RATIO"], "{value}");
        }
    }

    #[test]
    fn out_of_range_number_is_not_rounded_through_its_text_strict() {
        for value in UNROUNDABLE {
            let manager = lenient();
            manager.set_strict(true);
            let ratio = ratio_key();
            manager.register(&ratio).unwrap();
            let err = manager.register_provider(&unroundable(value)).unwrap_err();
            assert!(
                matches!(
                    &err,
                    ConfigError::ProviderValue {
                        key,
                        kind: ValidationKind::OutOfRange,
                        ..
                    } if key == "RATIO"
                ),
                "{value}: {err:?}"
            );
            assert_eq!(manager.get(&ratio).unwrap(), 0.5, "{value}");
        }
    }

    #[test]
    fn out_of_range_number_is_not_rounded_when_registered_later() {
        let manager = lenient();
        manager.set_strict(true);
        manager
            .register_provider(&unroundable(UNROUNDABLE[0]))
            .unwrap();
        let err = manager.register(&ratio_key()).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::ProviderValue {
                    kind: ValidationKind::OutOfRange,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn load_keeps_typing_and_snapshot_writes_the_text() {
        let loaded = provider().load().unwrap();
        assert_eq!(loaded["ADMIN_PASSWORD"], ConfigValue::Int(123_456));
        assert_eq!(loaded["NULL_TEXT"], ConfigValue::Null);

        let dir = temp_dir();
        let manager = lenient();
        let padded = string_key("ZERO_PADDED");
        manager.register(&padded).unwrap();
        manager.register_provider(&provider()).unwrap();
        let path = dir.join("snapshot.env");
        manager
            .save(
                &env_provider(path.clone(), EnvSource::None),
                SaveMode::Snapshot,
            )
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "ZERO_PADDED=\"007\"");
    }
}

mod filter {
    use super::*;

    #[test]
    fn prefix_keeps_unrelated_variables_out_of_the_manager() {
        let dir = temp_dir();
        let file = dir.write(".env", "APP_NAME=demo\nOTHER_FILE_VAR=1\n");
        let provider = env_provider(
            file,
            fixed(&[
                ("APP_PORT", "8080"),
                ("CLOUD_SECRET_KEY", "unrelated-credential"),
                ("HOME", "/home/user"),
            ]),
        )
        .with_prefix("APP_");
        let loaded = provider.load().unwrap();
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["APP_NAME", "APP_PORT"]);

        let manager = lenient();
        manager.register_provider(&provider).unwrap();
        assert!(format!("{manager:?}").contains("pending_raw: 2"));
        // Kept variables still reach keys registered later.
        let port = ConfigKey::<u16>::builder("APP_PORT").build().unwrap();
        manager.register(&port).unwrap();
        assert_eq!(manager.get(&port).unwrap(), 8080);
        assert_eq!(manager.discard_unregistered(), 1);
        assert!(format!("{manager:?}").contains("pending_raw: 0"));
        let name = string_key("APP_NAME");
        manager.register(&name).unwrap();
        assert!(matches!(
            manager.get(&name),
            Err(ConfigError::NotSet { .. })
        ));
    }

    #[test]
    fn allowed_keys_and_prefixes_combine() {
        let provider = EnvProvider::new("env")
            .with_source(fixed(&[
                ("PORT", "1"),
                ("HOST", "h"),
                ("APP_A", "a"),
                ("DB_B", "b"),
                ("CLOUD", "c"),
            ]))
            .environment_only()
            .with_prefix("APP_")
            .with_prefix("DB_")
            .with_allowed_keys(["PORT", "HOST"]);
        assert_eq!(
            provider.load().unwrap().keys().collect::<Vec<_>>(),
            ["APP_A", "DB_B", "HOST", "PORT"]
        );
    }

    #[test]
    fn secret_pointer_of_an_admitted_key_passes_the_filter() {
        let dir = temp_dir();
        let secret = dir.write("token.txt", "s3cret\n");
        let pointer = secret.to_str().unwrap();
        let provider = EnvProvider::new("env")
            .with_source(fixed(&[
                ("APP_TOKEN_FILE", pointer),
                ("OTHER_FILE", pointer),
            ]))
            .environment_only()
            .with_secret_file_suffix("_FILE")
            .unwrap()
            .with_secret_keys(["APP_TOKEN", "OTHER"])
            .with_prefix("APP_");
        let loaded = provider.load().unwrap();
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["APP_TOKEN"]);
        assert_eq!(
            loaded["APP_TOKEN"],
            ConfigValue::String("s3cret".to_owned())
        );
    }
}

//! The shared JSON vectors.

#![cfg(all(feature = "json", not(target_arch = "wasm32")))]

mod common;
#[path = "common/save.rs"]
mod save;
#[path = "common/vectors.rs"]
mod vectors;

use std::collections::BTreeMap;
use std::fs;

use pawells_config::error::ProviderError;
use pawells_config::json::JsonProvider;
use pawells_config::key::ConfigKey;
use pawells_config::provider::ConfigProvider;

use crate::common::TempDir;
use crate::save::save_case;
use crate::vectors::{cases, str_of, typed};

#[test]
fn flatten() {
    let dir = TempDir::new("pawells-config-vectors-flatten");
    let path = dir.join("config.json");
    let provider = JsonProvider::new("json").with_path(&path).unwrap();
    for case in cases("json-flatten.json") {
        fs::write(&path, str_of(&case, "input")).unwrap();
        let loaded = provider.load();
        match case["error"].as_str() {
            Some("parse") => {
                assert!(matches!(loaded, Err(ProviderError::Parse { .. })), "{case}");
            }
            Some("key_collision") => {
                assert!(
                    matches!(loaded, Err(ProviderError::KeyCollision { .. })),
                    "{case}"
                );
            }
            Some(other) => panic!("unknown error {other}"),
            None => {
                let expected: BTreeMap<_, _> = case["result"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| (key.clone(), typed(value)))
                    .collect();
                assert_eq!(loaded.unwrap(), expected, "{case}");
            }
        }
    }
}

#[test]
fn save() {
    let dir = TempDir::new("pawells-config-vectors-json");
    let path = dir.join("saved.json");
    let provider = JsonProvider::new("json").with_path(&path).unwrap();
    for case in cases("save.json") {
        let (mode, entries) = save_case(&case);
        provider.save(&entries, mode).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            str_of(&case, "json"),
            "{case}"
        );
    }
}

#[test]
fn key_names() {
    for case in cases("key-names.json") {
        let built = ConfigKey::<String>::builder(str_of(&case, "key")).build();
        assert_eq!(built.is_ok(), case["valid"].as_bool().unwrap(), "{case}");
    }
}

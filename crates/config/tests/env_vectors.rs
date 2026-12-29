//! The shared `.env` vectors.

#![cfg(all(feature = "env", not(target_arch = "wasm32")))]

mod common;
#[path = "common/save.rs"]
mod save;
#[path = "common/vectors.rs"]
mod vectors;

use std::collections::BTreeMap;
use std::fs;

use pawells_config::env::{EnvProvider, EnvSource, parse_dotenv, quote_dotenv_value};
use pawells_config::provider::{ConfigProvider, SaveMode};

use crate::common::TempDir;
use crate::save::save_case;
use crate::vectors::{cases, str_of, typed};

#[test]
fn parse() {
    for case in cases("dotenv-parse.json") {
        let expected: BTreeMap<String, String> = case["result"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
            .collect();
        assert_eq!(parse_dotenv(str_of(&case, "input")), expected, "{case}");
    }
}

#[test]
fn quote() {
    for case in cases("dotenv-quote.json") {
        let value = str_of(&case, "value");
        let quoted = str_of(&case, "quoted");
        assert_eq!(quote_dotenv_value(value), quoted, "{case}");
        let parsed = parse_dotenv(&format!("K={quoted}"));
        assert_eq!(parsed.get("K").map(String::as_str), Some(value), "{case}");
    }
}

#[test]
fn typing() {
    for case in cases("env-typing.json") {
        let input = str_of(&case, "input").to_owned();
        let provider = EnvProvider::new("env")
            .with_source(EnvSource::Fixed(BTreeMap::from([("K".to_owned(), input)])))
            .environment_only();
        let loaded = provider.load().unwrap();
        assert_eq!(loaded.get("K"), Some(&typed(&case["value"])), "{case}");
    }
}

#[test]
fn save() {
    let dir = TempDir::new("pawells-config-vectors-env");
    let path = dir.join("saved.env");
    let provider = EnvProvider::new("env")
        .with_path(&path)
        .unwrap()
        .with_source(EnvSource::None);
    for case in cases("save.json") {
        let (mode, entries): (SaveMode, _) = save_case(&case);
        provider.save(&entries, mode).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            str_of(&case, "env"),
            "{case}"
        );
    }
}

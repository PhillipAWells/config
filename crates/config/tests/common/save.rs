//! The entries of the shared save vectors.

use pawells_config::provider::{SaveEntry, SaveMode};
use serde_json::Value;

use super::vectors::{str_of, typed};

/// The mode and entries of one save case.
pub fn save_case(case: &Value) -> (SaveMode, Vec<SaveEntry>) {
    let mode = match str_of(case, "mode") {
        "template" => SaveMode::Template,
        "snapshot" => SaveMode::Snapshot,
        other => panic!("unknown mode {other}"),
    };
    let entries = case["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            SaveEntry::new(
                str_of(entry, "key"),
                str_of(entry, "section"),
                str_of(entry, "field"),
                (!entry["value"].is_null()).then(|| typed(&entry["value"])),
                entry["secret"].as_bool().unwrap(),
                entry["description"].as_str().map(str::to_owned),
            )
        })
        .collect();
    (mode, entries)
}

//! The `stats()` snapshot: outcome counts, error kinds and value-free output.

mod common;

use crate::common::lenient;
use pawells_config::error::ConfigError;
use pawells_config::key::ConfigKey;
use pawells_config::manager::ConfigManager;
use pawells_config::memory::MemoryProvider;
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "sentinel-secret-value-7f3a";

fn kind_count(manager: &ConfigManager, kind: &str) -> u64 {
    let index = ConfigError::KINDS
        .iter()
        .position(|name| *name == kind)
        .unwrap();
    manager.stats().errors_by_kind[index]
}

#[test]
fn fresh_manager_reports_zero() {
    let stats = lenient().stats();
    assert_eq!(stats, pawells_config::stats::ConfigStats::default());
}

#[test]
fn counts_operations_by_outcome() {
    let key = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.register(&key).unwrap();
    manager.get(&key).unwrap();
    manager.get_value("PORT").unwrap();
    assert!(manager.get_value("MISSING").is_err());
    manager.set(&key, 81).unwrap();
    let provider = MemoryProvider::new("mem").with("PORT", ConfigValue::Int(9000));
    manager.register_provider(&provider).unwrap();

    let stats = manager.stats();
    assert_eq!(stats.registrations.ok, 2);
    assert_eq!((stats.reads.ok, stats.reads.error), (2, 1));
    assert_eq!((stats.writes.ok, stats.writes.error), (1, 0));
    assert_eq!(stats.provider_loads.ok, 1);
    assert_eq!(kind_count(&manager, "not_registered"), 1);
}

#[test]
fn counts_rejected_provider_values_as_warnings() {
    let key = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&key).unwrap();
    let provider = MemoryProvider::new("mem").with("PORT", ConfigValue::Int(70_000));
    manager.register_provider(&provider).unwrap();
    assert_eq!(manager.stats().validation_warnings, 1);
}

#[test]
fn strict_failure_counts_by_kind() {
    let key = ConfigKey::<u16>::builder("PORT").build().unwrap();
    let manager = lenient();
    manager.set_strict(true);
    manager.register(&key).unwrap();
    let provider = MemoryProvider::new("mem").with("PORT", ConfigValue::Int(70_000));
    assert!(manager.register_provider(&provider).is_err());
    assert_eq!(manager.stats().provider_loads.error, 1);
    assert_eq!(kind_count(&manager, "provider_value"), 1);
}

#[test]
fn reset_keeps_counters() {
    let manager = lenient();
    manager
        .register(&ConfigKey::<u16>::builder("A").build().unwrap())
        .unwrap();
    manager.reset();
    assert_eq!(manager.stats().registrations.ok, 1);
}

#[test]
fn every_error_kind_is_listed() {
    let errors = [
        ConfigError::Registration { key: String::new() },
        ConfigError::NotRegistered { key: String::new() },
        ConfigError::NotSet { key: String::new() },
        ConfigError::Required { key: String::new() },
        ConfigError::InvalidKey { key: String::new() },
    ];
    for err in &errors {
        assert!(ConfigError::KINDS.contains(&err.kind()));
    }
    let mut kinds = ConfigError::KINDS.to_vec();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), ConfigError::KINDS.len());
}

#[test]
fn snapshot_never_holds_a_value() {
    let key = ConfigKey::<String>::builder("TOKEN_SENTINEL_KEY")
        .secret()
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&key).unwrap();
    manager.set(&key, SENTINEL.to_owned()).unwrap();
    assert_eq!(manager.get(&key).unwrap(), SENTINEL);
    let provider = MemoryProvider::new("prov-name-sentinel").with(
        "TOKEN_SENTINEL_KEY",
        ConfigValue::String(SENTINEL.to_owned()),
    );
    manager.register_provider(&provider).unwrap();
    let text = format!("{:?}", manager.stats());
    assert!(!text.contains(SENTINEL));
    assert!(!text.contains("TOKEN_SENTINEL_KEY"));
    assert!(!text.contains("prov-name-sentinel"));
}

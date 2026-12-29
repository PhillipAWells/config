//! The `stats()` snapshot of `CredentialConfigProvider`: counts, closed error
//! kinds and value-free output.

#![cfg(feature = "credentials")]

mod common;

use std::sync::Arc;

use crate::common::block_on;
use pawells_config::credentials::MemoryCredentialProvider;
use pawells_config::credentials::{CredentialConfigProvider, ERROR_KINDS};
use pawells_config::live::{LiveConfigProvider, LiveWrite};
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "sentinel-secret-value-4d2b";

fn provider() -> CredentialConfigProvider {
    let mut provider = CredentialConfigProvider::new(
        "provider-sentinel",
        Arc::new(MemoryCredentialProvider::new()),
        "credential-key-sentinel",
    )
    .unwrap();
    provider.allow("DB_PASSWORD").unwrap();
    provider
}

fn kind_count(provider: &CredentialConfigProvider, kind: &str) -> u64 {
    let index = ERROR_KINDS.iter().position(|name| *name == kind).unwrap();
    provider.stats().errors_by_kind[index]
}

#[test]
fn counts_reads_writes_and_snapshots() {
    let provider = provider();
    let value = ConfigValue::String(SENTINEL.to_owned());
    block_on(provider.set(LiveWrite::new("DB_PASSWORD", &value, true))).unwrap();
    assert!(block_on(provider.get("DB_PASSWORD")).unwrap().is_some());
    assert!(block_on(provider.get("NOT_ALLOWED")).unwrap().is_none());
    block_on(provider.snapshot()).unwrap();

    let stats = provider.stats();
    assert_eq!(stats.write_ok, 1);
    assert_eq!(stats.read_hits, 2, "the get and the snapshot's read");
    assert_eq!(stats.read_misses, 1);
    assert_eq!(stats.snapshot_ok, 1);
    assert_eq!(stats.read_errors + stats.write_errors, 0);
}

#[test]
fn counts_failures_by_closed_kind() {
    let provider = provider();
    let value = ConfigValue::String("x".to_owned());
    assert!(block_on(provider.set(LiveWrite::new("OTHER", &value, true))).is_err());
    let null = ConfigValue::Null;
    assert!(block_on(provider.set(LiveWrite::new("DB_PASSWORD", &null, true))).is_err());

    let stats = provider.stats();
    assert_eq!(stats.write_errors, 2);
    assert_eq!(kind_count(&provider, "unsupported"), 1);
    assert_eq!(kind_count(&provider, "serialization"), 1);
}

#[test]
fn error_kinds_are_distinct() {
    let mut kinds = ERROR_KINDS.to_vec();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), ERROR_KINDS.len());
}

#[test]
fn snapshot_never_holds_a_value_or_name() {
    let provider = provider();
    let value = ConfigValue::String(SENTINEL.to_owned());
    block_on(provider.set(LiveWrite::new("DB_PASSWORD", &value, true))).unwrap();
    block_on(provider.get("DB_PASSWORD")).unwrap();
    let text = format!("{:?}", provider.stats());
    for needle in [
        SENTINEL,
        "DB_PASSWORD",
        "provider-sentinel",
        "credential-key-sentinel",
    ] {
        assert!(!text.contains(needle), "stats leaked {needle}");
    }
}

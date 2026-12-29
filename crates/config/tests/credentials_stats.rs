//! The `stats()` snapshot of `CredentialStore`: counts, error codes and
//! value-free output.

#![cfg(feature = "credentials")]

mod common;

use std::sync::Arc;

use crate::common::block_on;
use pawells_config::credentials::CredentialErrorCode;
use pawells_config::credentials::CredentialStore;
use pawells_config::credentials::ListOptions;
use pawells_config::credentials::MemoryCredentialProvider;
use pawells_config::credentials::SecretString;

const SENTINEL: &str = "sentinel-secret-value-9c1e";

fn code_count(store: &CredentialStore, code: CredentialErrorCode) -> u64 {
    store.stats().errors_by_code[code.index()]
}

#[test]
fn fresh_store_reports_zero() {
    assert_eq!(
        CredentialStore::new().stats(),
        pawells_config::credentials::CredentialStats::default()
    );
}

#[test]
fn counts_operations_by_outcome() {
    let store = CredentialStore::new();
    store
        .register_provider(Arc::new(MemoryCredentialProvider::new()))
        .unwrap();
    assert!(
        store
            .register_provider(Arc::new(MemoryCredentialProvider::new()))
            .is_err()
    );
    block_on(store.set("api", &SecretString::new(SENTINEL))).unwrap();
    block_on(store.get("api")).unwrap();
    assert!(block_on(store.get("absent")).is_err());
    assert!(block_on(store.exists("api")).unwrap());
    block_on(store.list(&ListOptions::new())).unwrap();
    block_on(store.delete("api")).unwrap();

    let stats = store.stats();
    assert_eq!((stats.registrations.ok, stats.registrations.error), (1, 1));
    assert_eq!((stats.sets.ok, stats.sets.error), (1, 0));
    assert_eq!((stats.gets.ok, stats.gets.error), (1, 1));
    assert_eq!(stats.exists.ok, 1);
    assert_eq!(stats.lists.ok, 1);
    assert_eq!(stats.deletes.ok, 1);
    assert_eq!(code_count(&store, CredentialErrorCode::NotFound), 1);
    assert_eq!(
        code_count(&store, CredentialErrorCode::ProviderAlreadyRegistered),
        1
    );
}

#[test]
fn missing_default_provider_counts_as_error() {
    let store = CredentialStore::new();
    assert!(block_on(store.get("k")).is_err());
    assert_eq!(store.stats().gets.error, 1);
    assert_eq!(
        code_count(&store, CredentialErrorCode::ProviderNotRegistered),
        1
    );
}

#[test]
fn error_codes_are_listed_in_index_order() {
    for (position, code) in CredentialErrorCode::ALL.iter().enumerate() {
        assert_eq!(code.index(), position);
    }
    let mut names: Vec<_> = CredentialErrorCode::ALL
        .iter()
        .map(|code| code.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), CredentialErrorCode::ALL.len());
}

#[test]
fn snapshot_never_holds_a_secret_or_key() {
    let store = CredentialStore::new();
    store
        .register_provider_in("ns-sentinel", Arc::new(MemoryCredentialProvider::new()))
        .unwrap();
    store
        .register_provider(Arc::new(MemoryCredentialProvider::new()))
        .unwrap();
    block_on(store.set("key-sentinel", &SecretString::new(SENTINEL))).unwrap();
    let text = format!("{:?}", store.stats());
    assert!(!text.contains(SENTINEL));
    assert!(!text.contains("key-sentinel"));
    assert!(!text.contains("ns-sentinel"));
}

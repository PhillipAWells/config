//! The cost contract of `snapshot`: one store read per allowlisted key, in
//! ascending key order, and none for any other key.

#![cfg(feature = "credentials")]

mod common;

use std::sync::{Arc, Mutex};

use crate::common::block_on;
use pawells_config::credentials::CredentialConfigProvider;
use pawells_config::credentials::{CredentialFuture, ListOptions};
use pawells_config::credentials::{CredentialProvider, MemoryCredentialProvider, SecretString};
use pawells_config::provider::ConfigProvider;

/// A memory store that records the key of every call that reaches it.
#[derive(Default)]
struct Recording {
    inner: MemoryCredentialProvider,
    calls: Mutex<Vec<String>>,
}

impl Recording {
    fn record(&self, call: String) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(call);
        }
    }

    fn take(&self) -> Vec<String> {
        self.calls
            .lock()
            .map(|mut calls| std::mem::take(&mut *calls))
            .unwrap()
    }
}

impl CredentialProvider for Recording {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        self.record(format!("get {key}"));
        self.inner.get(key)
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
        self.record(format!("set {key}"));
        self.inner.set(key, value)
    }

    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
        self.record(format!("delete {key}"));
        self.inner.delete(key)
    }

    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        self.record("list".to_owned());
        self.inner.list(options)
    }
}

#[test]
fn a_snapshot_reads_each_allowlisted_key_once_in_ascending_order() {
    let store = Arc::new(Recording::default());
    for key in ["app/B", "app/OUTSIDE", "other/A"] {
        block_on(store.inner.set(key, &SecretString::new("v"))).unwrap();
    }
    let credentials: Arc<dyn CredentialProvider> = Arc::clone(&store) as _;
    let mut provider = CredentialConfigProvider::new("secrets", credentials, "app").unwrap();
    provider.allow_keys(["C", "A", "B"]).unwrap();

    let snapshot = block_on(provider.snapshot()).unwrap();
    assert_eq!(store.take(), ["get app/A", "get app/B", "get app/C"]);
    // Only the key with a credential is in the snapshot.
    let values = snapshot.load().unwrap();
    assert_eq!(values.keys().collect::<Vec<_>>(), ["B"]);

    // An empty allowlist makes no store call at all.
    let empty = CredentialConfigProvider::new(
        "secrets",
        Arc::clone(&store) as Arc<dyn CredentialProvider>,
        "app",
    )
    .unwrap();
    assert!(block_on(empty.snapshot()).unwrap().is_empty());
    assert!(store.take().is_empty());
}

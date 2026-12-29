//! The provider contract, run against every credential provider.

#![cfg(feature = "credentials")]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::block_on;
use pawells_config::credentials::{CipherError, CredentialErrorCode};
use pawells_config::credentials::{CredentialConfigProvider, PROVIDER_ID};
use pawells_config::credentials::{CredentialFuture, ListOptions};
use pawells_config::credentials::{
    CredentialProvider, CredentialStoreError, MemoryCredentialProvider, NamespacedCredentialStore,
    SecretString,
};
use pawells_config::error::ProviderError;
use pawells_config::live::{LiveConfigProvider, LiveWrite};
use pawells_config::provider::ConfigProvider;
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "s3cr3t-sentinel-value";

fn memory() -> Arc<dyn CredentialProvider> {
    Arc::new(MemoryCredentialProvider::new())
}

fn namespaced() -> Arc<dyn CredentialProvider> {
    Arc::new(NamespacedCredentialStore::new(memory(), "prod").expect("valid namespace"))
}

fn text(value: &str) -> ConfigValue {
    ConfigValue::String(value.to_owned())
}

fn build(credentials: &Arc<dyn CredentialProvider>) -> CredentialConfigProvider {
    let mut provider = CredentialConfigProvider::new("secrets", Arc::clone(credentials), "app")
        .expect("valid credential key");
    provider
        .allow_keys(["DB_PASSWORD", "API_TOKEN", "db.host"])
        .expect("valid keys");
    provider
}

fn get(
    provider: &CredentialConfigProvider,
    key: &str,
) -> Result<Option<ConfigValue>, ProviderError> {
    block_on(provider.get(key))
}

fn set(
    provider: &CredentialConfigProvider,
    key: &str,
    value: &ConfigValue,
) -> Result<(), ProviderError> {
    block_on(provider.set(LiveWrite::new(key, value, true)))
}

fn stored(credentials: &Arc<dyn CredentialProvider>, key: &str) -> Option<String> {
    block_on(credentials.get(key))
        .ok()
        .map(|secret| secret.expose_secret().to_owned())
}

/// The behaviour every credential provider must show through the config provider.
fn contract(make: fn() -> Arc<dyn CredentialProvider>) {
    // A value is stored at `<credential key>/<config key>` and read back.
    let credentials = make();
    let provider = build(&credentials);
    assert_eq!(get(&provider, "DB_PASSWORD"), Ok(None));
    set(&provider, "DB_PASSWORD", &text("hunter2")).unwrap();
    assert_eq!(
        stored(&credentials, "app/DB_PASSWORD").as_deref(),
        Some("hunter2")
    );
    assert_eq!(get(&provider, "DB_PASSWORD"), Ok(Some(text("hunter2"))));

    // Writing again replaces the value; the empty string is a value.
    set(&provider, "DB_PASSWORD", &text("")).unwrap();
    assert_eq!(get(&provider, "DB_PASSWORD"), Ok(Some(text(""))));

    // Scalars are stored as their text form.
    set(&provider, "API_TOKEN", &ConfigValue::Int(42)).unwrap();
    assert_eq!(stored(&credentials, "app/API_TOKEN").as_deref(), Some("42"));
    set(&provider, "API_TOKEN", &ConfigValue::Bool(true)).unwrap();
    assert_eq!(
        stored(&credentials, "app/API_TOKEN").as_deref(),
        Some("true")
    );
    set(&provider, "API_TOKEN", &ConfigValue::UInt(u64::MAX)).unwrap();
    assert_eq!(
        stored(&credentials, "app/API_TOKEN"),
        Some(u64::MAX.to_string())
    );

    // A dotted config key is an ordinary key.
    set(&provider, "db.host", &text("db.internal")).unwrap();
    assert_eq!(get(&provider, "db.host"), Ok(Some(text("db.internal"))));

    // Lists and Null have no text form.
    assert_eq!(
        set(
            &provider,
            "API_TOKEN",
            &ConfigValue::StringList(vec!["a".to_owned()])
        ),
        Err(ProviderError::Serialization)
    );
    assert_eq!(
        set(&provider, "API_TOKEN", &ConfigValue::Null),
        Err(ProviderError::Serialization)
    );
    assert_eq!(
        stored(&credentials, "app/API_TOKEN"),
        Some(u64::MAX.to_string())
    );

    // Only allowlisted keys are read or written; the store is not consulted for others.
    block_on(credentials.set("app/OTHER", &SecretString::new("other"))).unwrap();
    assert_eq!(get(&provider, "OTHER"), Ok(None));
    assert_eq!(
        set(&provider, "OTHER", &text("x")),
        Err(ProviderError::Unsupported {
            provider: PROVIDER_ID
        })
    );
    assert_eq!(stored(&credentials, "app/OTHER").as_deref(), Some("other"));

    // A different credential key is a different space.
    let mut sibling =
        CredentialConfigProvider::new("secrets", Arc::clone(&credentials), "billing").unwrap();
    sibling.allow("DB_PASSWORD").unwrap();
    assert_eq!(get(&sibling, "DB_PASSWORD"), Ok(None));

    // The snapshot holds the present allowlisted keys.
    let snapshot = block_on(provider.snapshot()).unwrap();
    let loaded = snapshot.load().unwrap();
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded.get("DB_PASSWORD"), Some(&text("")));
    assert_eq!(loaded.get("API_TOKEN"), Some(&text(&u64::MAX.to_string())));
    assert_eq!(loaded.get("db.host"), Some(&text("db.internal")));
    assert_eq!(snapshot.name(), "secrets");
    assert!(!format!("{snapshot:?}").contains("db.internal"));
}

#[test]
fn the_memory_provider_satisfies_the_contract() {
    contract(memory);
}

#[test]
fn a_namespaced_provider_satisfies_the_contract() {
    contract(namespaced);
}

#[test]
fn keys_that_break_the_safety_rule_are_rejected_at_configuration_time() {
    let credentials = memory();
    for bad in [
        "",
        "   ",
        "a/b",
        "a\\b",
        "..",
        "a\nb",
        "a\u{1b}[31m",
        "a\0b",
        "\u{7f}",
        "a\rb",
    ] {
        let by_key = CredentialConfigProvider::new("p", Arc::clone(&credentials), bad);
        assert!(
            matches!(by_key, Err(ProviderError::InvalidKey { .. })),
            "{bad:?}"
        );
        let mut provider = build(&credentials);
        assert_eq!(
            provider.allow(bad).map(|_| ()),
            Err(ProviderError::InvalidKey {
                key: bad.to_owned()
            }),
            "{bad:?}"
        );
        assert!(!provider.is_allowed(bad));
    }
}

#[test]
fn a_rejected_allow_keys_leaves_the_allowlist_unchanged() {
    let credentials = memory();
    let mut provider = build(&credentials);
    let result = provider
        .allow_keys(["GOOD", "a/b", "ALSO_GOOD"])
        .map(|_| ());
    assert_eq!(
        result,
        Err(ProviderError::InvalidKey {
            key: "a/b".to_owned()
        })
    );
    // The caller keeps the provider, and nothing of the rejected batch was added.
    assert!(!provider.is_allowed("GOOD"));
    assert!(!provider.is_allowed("ALSO_GOOD"));
    for kept in ["DB_PASSWORD", "API_TOKEN", "db.host"] {
        assert!(provider.is_allowed(kept), "{kept}");
    }
    // The provider still accepts further keys, and calls chain.
    provider.allow("GOOD").unwrap().allow("ALSO_GOOD").unwrap();
    assert!(provider.is_allowed("GOOD") && provider.is_allowed("ALSO_GOOD"));
}

#[test]
fn an_empty_or_blank_provider_name_is_rejected() {
    for bad in ["", " ", "\t\n"] {
        assert_eq!(
            CredentialConfigProvider::new(bad, memory(), "app").map(|_| ()),
            Err(ProviderError::InvalidProviderName),
            "{bad:?}"
        );
    }
    for good in ["secrets", " padded ", "a/b"] {
        let provider = CredentialConfigProvider::new(good, memory(), "app").unwrap();
        assert_eq!(provider.name(), good);
    }
}

#[test]
fn a_missing_credential_is_absent_and_a_namespace_keeps_services_apart() {
    let base = memory();
    let prod: Arc<dyn CredentialProvider> =
        Arc::new(NamespacedCredentialStore::new(Arc::clone(&base), "prod").unwrap());
    let staging: Arc<dyn CredentialProvider> =
        Arc::new(NamespacedCredentialStore::new(Arc::clone(&base), "staging").unwrap());
    let in_prod = build(&prod);
    let in_staging = build(&staging);
    set(&in_prod, "DB_PASSWORD", &text("prod-pass")).unwrap();
    assert_eq!(get(&in_staging, "DB_PASSWORD"), Ok(None));
    assert_eq!(get(&in_prod, "DB_PASSWORD"), Ok(Some(text("prod-pass"))));
}

/// Builds the error a [`Broken`] operation returns.
type Fault = fn() -> CredentialStoreError;

/// A credential provider over a memory store whose `get`, `set` and `list`
/// can each fail with a chosen error, for every key or for one storage key
/// only; everything else is served by the memory store. It counts the calls
/// that reach it.
#[derive(Default)]
struct Broken {
    inner: MemoryCredentialProvider,
    get: Option<Fault>,
    set: Option<Fault>,
    list: Option<Fault>,
    only_key: Option<&'static str>,
    calls: AtomicUsize,
}

impl Broken {
    fn fault(&self, fault: Option<Fault>, key: Option<&str>) -> Option<CredentialStoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let fault = fault?;
        match (self.only_key, key) {
            (Some(only), Some(key)) if only != key => None,
            _ => Some(fault()),
        }
    }
}

impl CredentialProvider for Broken {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        match self.fault(self.get, Some(key)) {
            Some(error) => Box::pin(std::future::ready(Err(error))),
            None => self.inner.get(key),
        }
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
        match self.fault(self.set, Some(key)) {
            Some(error) => Box::pin(std::future::ready(Err(error))),
            None => self.inner.set(key, value),
        }
    }

    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.delete(key)
    }

    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        match self.fault(self.list, None) {
            Some(error) => Box::pin(std::future::ready(Err(error))),
            None => self.inner.list(options),
        }
    }
}

/// One error per `CredentialErrorCode`, with the code it must carry. String
/// fields hold the sentinel, so a mapped error that kept any of them is caught.
fn error_table() -> Vec<(CredentialErrorCode, Fault)> {
    vec![
        (CredentialErrorCode::NotFound, || {
            CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            }
        }),
        (CredentialErrorCode::InvalidKey, || {
            CredentialStoreError::InvalidKey { reason: "empty" }
        }),
        (CredentialErrorCode::NamespaceInvalid, || {
            CredentialStoreError::NamespaceInvalid { reason: "empty" }
        }),
        (CredentialErrorCode::ProviderNotRegistered, || {
            CredentialStoreError::ProviderNotRegistered {
                namespace: SENTINEL.to_owned(),
            }
        }),
        (CredentialErrorCode::ProviderAlreadyRegistered, || {
            CredentialStoreError::ProviderAlreadyRegistered {
                namespace: SENTINEL.to_owned(),
            }
        }),
        (CredentialErrorCode::KeyPrefixMismatch, || {
            CredentialStoreError::KeyPrefixMismatch {
                expected_prefix: "prod.".to_owned(),
                qualified_key: SENTINEL.to_owned(),
            }
        }),
        (CredentialErrorCode::StoreFailure, || {
            CredentialStoreError::StoreFailure {
                operation: "get",
                backend_code: Some("DOWN"),
            }
        }),
        (CredentialErrorCode::ConditionalSetConflict, || {
            CredentialStoreError::ConditionalSetConflict
        }),
        (CredentialErrorCode::ConditionalSetNotSupported, || {
            CredentialStoreError::ConditionalSetNotSupported
        }),
        (CredentialErrorCode::SetContention, || {
            CredentialStoreError::SetContention { attempts: 3 }
        }),
        (CredentialErrorCode::ReservedKey, || {
            CredentialStoreError::ReservedKey {
                key: SENTINEL.to_owned(),
            }
        }),
        (CredentialErrorCode::Cipher, || {
            CredentialStoreError::Cipher {
                error: CipherError::DecryptionFailed,
            }
        }),
    ]
}

/// The error a read or write of `app/DB_PASSWORD` must map `code` to, other
/// than the `Ok(None)` of a missing credential on a read.
fn mapped(code: CredentialErrorCode) -> ProviderError {
    let io = |kind| ProviderError::Backend {
        source_id: "app".to_owned(),
        kind,
    };
    match code {
        CredentialErrorCode::Cipher => ProviderError::Decryption,
        CredentialErrorCode::InvalidKey
        | CredentialErrorCode::NamespaceInvalid
        | CredentialErrorCode::KeyPrefixMismatch
        | CredentialErrorCode::ReservedKey => ProviderError::InvalidKey {
            key: "app/DB_PASSWORD".to_owned(),
        },
        CredentialErrorCode::NotFound => io(std::io::ErrorKind::NotFound),
        CredentialErrorCode::SetContention => io(std::io::ErrorKind::WouldBlock),
        _ => io(std::io::ErrorKind::Other),
    }
}

fn assert_value_free(error: &ProviderError, code: CredentialErrorCode) {
    assert!(!error.to_string().contains(SENTINEL), "{code}");
    assert!(!format!("{error:?}").contains(SENTINEL), "{code}");
}

/// A provider allowing `DB_PASSWORD` only, over `fake`.
fn over(fake: Broken) -> CredentialConfigProvider {
    let credentials: Arc<dyn CredentialProvider> = Arc::new(fake);
    let mut provider = CredentialConfigProvider::new("secrets", credentials, "app").unwrap();
    provider.allow("DB_PASSWORD").unwrap();
    provider
}

#[test]
fn the_error_table_has_one_row_per_credential_error_code() {
    let codes: std::collections::BTreeSet<CredentialErrorCode> = error_table()
        .into_iter()
        .map(|(code, fault)| {
            assert_eq!(fault().code(), code);
            code
        })
        .collect();
    // `CredentialErrorCode` is `#[non_exhaustive]`, so the count pins its
    // current twelve variants; a new code needs a row here and a mapping.
    assert_eq!(codes.len(), 12);
}

#[test]
fn every_credential_error_code_maps_to_a_value_free_provider_error() {
    for (code, fault) in error_table() {
        // Read.
        let read = get(
            &over(Broken {
                get: Some(fault),
                ..Broken::default()
            }),
            "DB_PASSWORD",
        );
        if code == CredentialErrorCode::NotFound {
            assert_eq!(read, Ok(None), "{code}");
        } else {
            let error = read.unwrap_err();
            assert_eq!(error, mapped(code), "{code}");
            assert_value_free(&error, code);
        }

        // Write; the written value is the sentinel.
        let write = set(
            &over(Broken {
                set: Some(fault),
                ..Broken::default()
            }),
            "DB_PASSWORD",
            &text(SENTINEL),
        )
        .unwrap_err();
        assert_eq!(write, mapped(code), "{code}");
        assert_value_free(&write, code);

        // Snapshot, over a store that holds the sentinel.
        let fake = Broken {
            get: Some(fault),
            ..Broken::default()
        };
        block_on(
            fake.inner
                .set("app/DB_PASSWORD", &SecretString::new(SENTINEL)),
        )
        .unwrap();
        let snapshot = block_on(over(fake).snapshot());
        if code == CredentialErrorCode::NotFound {
            assert!(snapshot.unwrap().is_empty(), "{code}");
        } else {
            let error = snapshot.unwrap_err();
            assert_eq!(error, mapped(code), "{code}");
            assert_value_free(&error, code);
        }
    }
}

#[test]
fn a_failing_key_fails_only_that_key() {
    let fake = Broken {
        get: Some(|| CredentialStoreError::StoreFailure {
            operation: "get",
            backend_code: None,
        }),
        set: Some(|| CredentialStoreError::SetContention { attempts: 2 }),
        only_key: Some("app/DB_PASSWORD"),
        ..Broken::default()
    };
    block_on(fake.inner.set("app/API_TOKEN", &SecretString::new("t"))).unwrap();
    let credentials: Arc<dyn CredentialProvider> = Arc::new(fake);
    let provider = build(&credentials);

    assert_eq!(get(&provider, "API_TOKEN"), Ok(Some(text("t"))));
    assert_eq!(get(&provider, "db.host"), Ok(None));
    assert!(matches!(
        get(&provider, "DB_PASSWORD"),
        Err(ProviderError::Backend {
            kind: std::io::ErrorKind::Other,
            ..
        })
    ));
    set(&provider, "db.host", &text("h")).unwrap();
    assert_eq!(get(&provider, "db.host"), Ok(Some(text("h"))));
    assert!(matches!(
        set(&provider, "DB_PASSWORD", &text(SENTINEL)),
        Err(ProviderError::Backend {
            kind: std::io::ErrorKind::WouldBlock,
            ..
        })
    ));
    // One failing allowlisted key fails the whole snapshot.
    assert!(block_on(provider.snapshot()).is_err());
}

#[test]
fn a_key_outside_the_allowlist_never_reaches_a_failing_store() {
    let fake = Arc::new(Broken {
        get: Some(|| CredentialStoreError::StoreFailure {
            operation: "get",
            backend_code: None,
        }),
        set: Some(|| CredentialStoreError::StoreFailure {
            operation: "set",
            backend_code: None,
        }),
        list: Some(|| CredentialStoreError::StoreFailure {
            operation: "list",
            backend_code: None,
        }),
        ..Broken::default()
    });
    let credentials: Arc<dyn CredentialProvider> = Arc::clone(&fake) as _;
    let provider = build(&credentials);
    assert_eq!(get(&provider, "OTHER"), Ok(None));
    assert_eq!(
        set(&provider, "OTHER", &text("x")),
        Err(ProviderError::Unsupported {
            provider: PROVIDER_ID
        })
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_snapshot_reads_the_allowlist_and_never_lists_the_store() {
    let fake = Broken {
        list: Some(|| CredentialStoreError::StoreFailure {
            operation: "list",
            backend_code: Some("DOWN"),
        }),
        ..Broken::default()
    };
    block_on(fake.inner.set("app/DB_PASSWORD", &SecretString::new("p"))).unwrap();
    let snapshot = block_on(over(fake).snapshot()).unwrap();
    assert_eq!(
        snapshot.load().unwrap().get("DB_PASSWORD"),
        Some(&text("p"))
    );
}

#[test]
fn debug_output_never_carries_a_value() {
    let credentials = memory();
    let provider = build(&credentials);
    set(&provider, "DB_PASSWORD", &text(SENTINEL)).unwrap();
    let rendered = format!("{provider:?}");
    assert!(!rendered.contains(SENTINEL));
    assert!(rendered.contains("allowed_keys"));
    let snapshot = block_on(provider.snapshot()).unwrap();
    assert!(!format!("{snapshot:?}").contains(SENTINEL));
    let value = ConfigValue::String(SENTINEL.to_owned());
    let write = LiveWrite::new("DB_PASSWORD", &value, true);
    assert!(!format!("{write:?}").contains(SENTINEL));
}

#[test]
fn a_nul_is_rejected_in_every_configured_key() {
    assert_eq!(
        CredentialConfigProvider::new("p", memory(), "a\0b").map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: "a\0b".to_owned()
        })
    );
    let mut provider = build(&memory());
    assert_eq!(
        provider.allow("a\0b").map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: "a\0b".to_owned()
        })
    );
    assert_eq!(
        provider.allow_keys(["GOOD", "a\0b"]).map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: "a\0b".to_owned()
        })
    );
    assert!(!provider.is_allowed("GOOD"));
}

#[test]
fn the_storage_key_length_is_checked_at_configuration_time() {
    let max = pawells_config::credentials::MAX_KEY_BYTES;
    assert_eq!(max, 1024);
    let credentials = memory();
    // "app" + "/" + key: the key may take the remaining 1020 bytes.
    let fits = "k".repeat(max - "app/".len());
    let too_long = "k".repeat(max - "app/".len() + 1);

    let mut provider = build(&credentials);
    provider.allow(fits.as_str()).unwrap();
    assert!(provider.is_allowed(&fits));
    // A key accepted at configuration time is accepted by the store.
    set(&provider, &fits, &text("v")).unwrap();
    assert_eq!(get(&provider, &fits), Ok(Some(text("v"))));

    assert_eq!(
        provider.allow(too_long.as_str()).map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: too_long.clone()
        })
    );
    assert!(!provider.is_allowed(&too_long));
    assert_eq!(
        provider
            .allow_keys(["OTHER", too_long.as_str()])
            .map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: too_long.clone()
        })
    );
    assert!(!provider.is_allowed("OTHER"));
}

#[test]
fn a_namespace_prefix_counts_toward_the_storage_key_limit() {
    let max = pawells_config::credentials::MAX_KEY_BYTES;
    let credentials = namespaced();
    // "prod." takes five bytes of the wrapped limit.
    assert_eq!(credentials.max_key_bytes(), max - "prod.".len());
    // "prod." + "app" + "/" + key: the key may take the remaining 1015 bytes.
    let fits = "k".repeat(max - "prod.app/".len());
    let too_long = "k".repeat(max - "prod.app/".len() + 1);
    // Fits the plain 1024-byte limit, so only the prefix pushes it over.
    assert!("app/".len() + too_long.len() <= max);

    let mut provider = build(&credentials);
    provider.allow(fits.as_str()).unwrap();
    set(&provider, &fits, &text("v")).unwrap();
    assert_eq!(get(&provider, &fits), Ok(Some(text("v"))));

    assert_eq!(
        provider.allow(too_long.as_str()).map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: too_long.clone()
        })
    );
    assert!(!provider.is_allowed(&too_long));
    assert_eq!(
        provider
            .allow_keys(["OTHER", too_long.as_str()])
            .map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: too_long.clone()
        })
    );
    assert!(!provider.is_allowed("OTHER"));

    // The credential key must leave room for a config key under the prefix.
    let longest = "c".repeat(max - "prod.".len() - 2);
    let mut provider = CredentialConfigProvider::new("p", namespaced(), longest.as_str()).unwrap();
    provider.allow("k").unwrap();
    let over = "c".repeat(max - "prod.".len() - 1);
    assert_eq!(
        CredentialConfigProvider::new("p", namespaced(), over.as_str()).map(|_| ()),
        Err(ProviderError::InvalidKey { key: over.clone() })
    );
}

#[test]
fn a_credential_key_must_leave_room_for_a_config_key() {
    let max = pawells_config::credentials::MAX_KEY_BYTES;
    // The longest credential key leaves one byte for "/" and one for a key.
    let longest = "c".repeat(max - 2);
    let mut provider = CredentialConfigProvider::new("p", memory(), longest.as_str()).unwrap();
    provider.allow("k").unwrap();
    assert_eq!(
        provider.allow("kk").map(|_| ()),
        Err(ProviderError::InvalidKey {
            key: "kk".to_owned()
        })
    );
    for len in [max - 1, max, max + 1] {
        let key = "c".repeat(len);
        assert_eq!(
            CredentialConfigProvider::new("p", memory(), key.as_str()).map(|_| ()),
            Err(ProviderError::InvalidKey { key: key.clone() }),
            "{len}"
        );
    }
}

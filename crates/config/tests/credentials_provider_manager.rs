//! The provider through `ConfigManager`: typed reads, live reads and a boot snapshot.

#![cfg(feature = "credentials")]

mod common;

use crate::common::lenient;
use std::sync::Arc;

use crate::common::block_on;
use pawells_config::credentials::CredentialConfigProvider;
use pawells_config::credentials::{CredentialProvider, MemoryCredentialProvider, SecretString};
use pawells_config::error::ConfigError;
use pawells_config::key::ConfigKey;
use pawells_config::live::LiveConfigProvider;
use pawells_config::value::ConfigValue;

const SENTINEL: &str = "s3cr3t-sentinel-value";

fn setup() -> (Arc<dyn CredentialProvider>, Arc<CredentialConfigProvider>) {
    let credentials: Arc<dyn CredentialProvider> = Arc::new(MemoryCredentialProvider::new());
    let mut provider =
        CredentialConfigProvider::new("secrets", Arc::clone(&credentials), "app").unwrap();
    provider
        .allow_keys(["DB_PASSWORD", "PORT", "DEBUG"])
        .unwrap();
    (credentials, Arc::new(provider))
}

#[test]
fn a_snapshot_boots_typed_keys_from_credential_text() {
    let (credentials, provider) = setup();
    block_on(credentials.set("app/PORT", &SecretString::new("8443"))).unwrap();
    block_on(credentials.set("app/DEBUG", &SecretString::new("true"))).unwrap();
    block_on(credentials.set("app/DB_PASSWORD", &SecretString::new(SENTINEL))).unwrap();

    let port = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .build()
        .unwrap();
    let debug = ConfigKey::<bool>::builder("DEBUG")
        .default_value(false)
        .build()
        .unwrap();
    let password = ConfigKey::<String>::builder("DB_PASSWORD")
        .secret()
        .build()
        .unwrap();
    let manager = lenient();
    for result in [
        manager.register(&port),
        manager.register(&debug),
        manager.register(&password),
    ] {
        result.unwrap();
    }
    manager
        .register_provider(&block_on(provider.snapshot()).unwrap())
        .unwrap();

    assert_eq!(manager.get(&port).unwrap(), 8443);
    assert!(manager.get(&debug).unwrap());
    assert_eq!(manager.get(&password).unwrap(), SENTINEL);
    // The manager redacts the secret key.
    assert!(!format!("{:?}", manager.redact()).contains(SENTINEL));
}

#[test]
fn live_reads_and_writes_go_through_the_credential_store() {
    let (credentials, provider) = setup();
    let port = ConfigKey::<u16>::builder("PORT")
        .default_value(80)
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&port).unwrap();
    let live: Arc<dyn LiveConfigProvider> = provider;
    manager.enable_live_reads(&port, live).unwrap();

    // No credential yet: the default.
    assert_eq!(block_on(manager.get_async(&port)).unwrap(), 80);

    // A write-through lands as text under `<credential key>/<config key>`.
    block_on(manager.set_async(&port, 9000)).unwrap();
    let stored = block_on(credentials.get("app/PORT")).unwrap();
    assert_eq!(stored.expose_secret(), "9000");

    // A change behind the manager's back is seen by the next live read.
    block_on(credentials.set("app/PORT", &SecretString::new("9100"))).unwrap();
    assert_eq!(block_on(manager.get_async(&port)).unwrap(), 9100);
}

#[test]
fn a_credential_that_is_not_a_number_is_a_validation_error_without_the_value() {
    let (credentials, provider) = setup();
    block_on(credentials.set("app/PORT", &SecretString::new(SENTINEL))).unwrap();
    let port = ConfigKey::<u16>::builder("PORT").secret().build().unwrap();
    let manager = lenient();
    manager.register(&port).unwrap();
    let live: Arc<dyn LiveConfigProvider> = provider;
    manager.enable_live_reads(&port, live).unwrap();

    let error = block_on(manager.get_async(&port)).unwrap_err();
    assert!(matches!(error, ConfigError::Validation { .. }), "{error:?}");
    assert!(!error.to_string().contains(SENTINEL));
    assert!(!format!("{error:?}").contains(SENTINEL));
}

#[test]
fn a_key_outside_the_allowlist_falls_back_to_the_default() {
    let (credentials, provider) = setup();
    block_on(credentials.set("app/TIMEOUT", &SecretString::new("30"))).unwrap();
    let timeout = ConfigKey::<u16>::builder("TIMEOUT")
        .default_value(5)
        .build()
        .unwrap();
    let manager = lenient();
    manager.register(&timeout).unwrap();
    let live: Arc<dyn LiveConfigProvider> = provider;
    manager.enable_live_reads(&timeout, live).unwrap();
    assert_eq!(block_on(manager.get_async(&timeout)).unwrap(), 5);
    assert!(matches!(
        block_on(manager.set_async(&timeout, 6)),
        Err(ConfigError::Provider(_))
    ));
}

#[test]
fn a_snapshot_is_independent_of_later_credential_changes() {
    let (credentials, provider) = setup();
    block_on(credentials.set("app/PORT", &SecretString::new("1"))).unwrap();
    let snapshot = block_on(provider.snapshot()).unwrap();
    block_on(credentials.set("app/PORT", &SecretString::new("2"))).unwrap();
    let loaded = pawells_config::provider::ConfigProvider::load(&snapshot).unwrap();
    assert_eq!(
        loaded.get("PORT"),
        Some(&ConfigValue::String("1".to_owned()))
    );
    assert_eq!(snapshot.len(), 1);
}

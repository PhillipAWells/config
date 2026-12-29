//! Pins the module surface: a removed or renamed name fails to compile.

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(feature = "credentials")]

mod common;

use std::sync::Arc;

use crate::common::block_on;
use pawells_config::credentials::{
    CipherError, CredentialErrorCode, CredentialFuture, CredentialProvider, CredentialStore,
    CredentialStoreError, DEFAULT_NAMESPACE, ListOptions, MAX_KEY_BYTES, MemoryCredentialProvider,
    NAMESPACE_SEPARATOR, NamespacedCredentialStore, SecretString, validate_key, validate_namespace,
};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn constants_and_validators() {
    assert_eq!(MAX_KEY_BYTES, 1024);
    assert_eq!(DEFAULT_NAMESPACE, "");
    assert_eq!(NAMESPACE_SEPARATOR, '.');
    validate_key("k").unwrap();
    assert!(validate_key("").is_err());
    validate_namespace("ns").unwrap();
    assert!(validate_namespace("a.b").is_err());
    // The namespace cap, by its full path.
    assert_eq!(pawells_config::credentials::MAX_NAMESPACE_BYTES, 256);
    assert!(validate_namespace(&"n".repeat(257)).is_err());
    assert_eq!(
        MemoryCredentialProvider::new().max_key_bytes(),
        MAX_KEY_BYTES
    );
}

#[test]
fn error_and_code() {
    let error: CredentialStoreError = validate_key("").unwrap_err();
    let code: CredentialErrorCode = error.code();
    assert_eq!(code, CredentialErrorCode::InvalidKey);
}

#[test]
fn cipher_error_is_always_available() {
    let error = CredentialStoreError::Cipher {
        error: CipherError::DecryptionFailed,
    };
    assert_eq!(error.code(), CredentialErrorCode::Cipher);
    assert_eq!(error.code().as_str(), "CREDENTIAL_CIPHER_FAILURE");
    let codes = [
        (CipherError::Malformed, "CIPHER_MALFORMED"),
        (
            CipherError::UnsupportedVersion,
            "CIPHER_UNSUPPORTED_VERSION",
        ),
        (
            CipherError::UnknownKeyId {
                key_id: "k1".to_owned(),
            },
            "CIPHER_UNKNOWN_KEY_ID",
        ),
        (CipherError::DecryptionFailed, "CIPHER_DECRYPTION_FAILED"),
        (CipherError::EncryptionFailed, "CIPHER_ENCRYPTION_FAILED"),
        (CipherError::TooLarge, "CIPHER_TOO_LARGE"),
        (CipherError::PlaintextRejected, "CIPHER_PLAINTEXT_REJECTED"),
        (
            CipherError::InvalidKeyRing { reason: "r" },
            "CIPHER_INVALID_KEY_RING",
        ),
        (CipherError::InvalidPadding, "CIPHER_INVALID_PADDING"),
        (CipherError::InvalidContext, "CIPHER_INVALID_CONTEXT"),
    ];
    for (error, code) in codes {
        assert_eq!(error.code(), code);
    }
}

#[test]
fn secret_and_options() {
    let secret = SecretString::new("v");
    assert_eq!(secret.expose_secret(), "v");
    let options = ListOptions::new()
        .with_prefix("p")
        .with_skip(1)
        .with_limit(2)
        .with_start_after("p1");
    assert_eq!(options.skip, 1);
    assert_eq!(options.start_after.as_deref(), Some("p1"));
    assert!(options.matches("p2") && !options.matches("p1"));
}

#[test]
fn provider_store_and_namespaced() {
    let memory = Arc::new(MemoryCredentialProvider::new());
    let provider: Arc<dyn CredentialProvider> = memory;
    let future: CredentialFuture<'_, bool> = provider.exists("k");
    assert!(!block_on(future).unwrap());

    let namespaced = NamespacedCredentialStore::new(Arc::clone(&provider), "ns").unwrap();
    block_on(namespaced.set("k", &SecretString::new("v"))).unwrap();
    assert_eq!(block_on(provider.exists("ns.k")), Ok(true));

    let store = CredentialStore::new();
    store.register_provider(provider).unwrap();
    block_on(store.set("a", &SecretString::new("b"))).unwrap();
    assert_eq!(block_on(store.get("a")).unwrap().expose_secret(), "b");
}

#[test]
fn send_sync_and_dyn_compatibility() {
    assert_send_sync::<SecretString>();
    assert_send_sync::<CredentialStoreError>();
    assert_send_sync::<ListOptions>();
    assert_send_sync::<MemoryCredentialProvider>();
    assert_send_sync::<NamespacedCredentialStore>();
    assert_send_sync::<CredentialStore>();
    assert_send_sync::<Arc<dyn CredentialProvider>>();
    assert_send_sync::<CipherError>();
}

#[cfg(feature = "testing")]
mod testing_surface {
    use std::sync::Arc;

    use pawells_config::credentials::testing::{
        ContractCase, ContractFailure, CredentialProviderFactory, HarnessError, MAX_POLLS,
        block_on, provider_cases, run_provider_case, run_provider_contract,
    };
    use pawells_config::credentials::{
        CredentialFuture, CredentialProvider, MemoryCredentialProvider,
    };

    struct Memory;

    impl CredentialProviderFactory for Memory {
        fn create<'a>(
            &'a self,
            _case: &'a str,
        ) -> CredentialFuture<'a, Arc<dyn CredentialProvider>> {
            let provider: Arc<dyn CredentialProvider> = Arc::new(MemoryCredentialProvider::new());
            Box::pin(std::future::ready(Ok(provider)))
        }
    }

    #[test]
    fn harness_names() {
        let cases: Vec<ContractCase> = provider_cases();
        assert!(!cases.is_empty());
        let failures: Vec<ContractFailure> = block_on(run_provider_contract(&Memory)).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        let first = cases.first().unwrap().name;
        block_on(run_provider_case(&Memory, first))
            .unwrap()
            .unwrap();
    }

    #[test]
    fn poll_budget() {
        let stuck = block_on(std::future::pending::<()>());
        assert_eq!(
            stuck,
            Err(HarnessError::PollBudgetExhausted { polls: MAX_POLLS })
        );
    }
}

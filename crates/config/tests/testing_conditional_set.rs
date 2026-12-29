//! The dedicated conditional-set error variants: stable codes, fixed
//! value-free text, the memory provider's conflict and the default
//! not-supported body.

#![cfg(feature = "testing")]

mod common;

use crate::common::block_on;
use pawells_config::credentials::{
    CredentialErrorCode, CredentialFuture, CredentialProvider, CredentialStoreError, ListOptions,
    MemoryCredentialProvider, SecretString, conditional_set_conflict,
    conditional_set_not_supported, is_conditional_set_conflict, is_conditional_set_not_supported,
};

const SENTINEL_KEY: &str = "sentinel-key-KEY";
const SENTINEL_VALUE: &str = "s3cr3t-sentinel-VALUE";

/// A provider that implements only the required methods.
struct Plain;

impl CredentialProvider for Plain {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        Box::pin(std::future::ready(Err(CredentialStoreError::NotFound {
            key: key.to_owned(),
        })))
    }

    fn set<'a>(&'a self, _key: &'a str, _value: &'a SecretString) -> CredentialFuture<'a, ()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn delete<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, ()> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn list<'a>(&'a self, _options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
}

#[test]
fn conflict_variant_code_and_text() {
    let error = conditional_set_conflict();
    assert_eq!(error, CredentialStoreError::ConditionalSetConflict);
    assert_eq!(error.code(), CredentialErrorCode::ConditionalSetConflict);
    assert_eq!(error.code().as_str(), "CONDITIONAL_SET_CONFLICT");
    assert_eq!(
        error.to_string(),
        "Credential conditional set conflicted with the stored value."
    );
    assert!(is_conditional_set_conflict(&error));
    assert!(!is_conditional_set_not_supported(&error));
}

#[test]
fn not_supported_variant_code_and_text() {
    let error = conditional_set_not_supported();
    assert_eq!(error, CredentialStoreError::ConditionalSetNotSupported);
    assert_eq!(
        error.code(),
        CredentialErrorCode::ConditionalSetNotSupported
    );
    assert_eq!(error.code().as_str(), "CONDITIONAL_SET_NOT_SUPPORTED");
    assert_eq!(
        error.to_string(),
        "Credential provider does not support a conditional set."
    );
    assert!(is_conditional_set_not_supported(&error));
    assert!(!is_conditional_set_conflict(&error));
}

#[test]
fn neither_variant_is_a_store_failure() {
    for error in [conditional_set_conflict(), conditional_set_not_supported()] {
        assert_ne!(error.code(), CredentialErrorCode::StoreFailure);
        assert!(!matches!(error, CredentialStoreError::StoreFailure { .. }));
        assert!(std::error::Error::source(&error).is_none());
    }
}

#[test]
fn memory_provider_returns_the_conflict_and_leaves_no_trace() {
    let provider = MemoryCredentialProvider::new();
    block_on(provider.set(SENTINEL_KEY, &SecretString::new("old"))).unwrap();

    let error = block_on(provider.set_if_equals(
        SENTINEL_KEY,
        &SecretString::new("other"),
        &SecretString::new(SENTINEL_VALUE),
    ))
    .unwrap_err();
    assert_eq!(error, CredentialStoreError::ConditionalSetConflict);
    for text in [
        error.to_string(),
        format!("{error:?}"),
        format!("{error:#?}"),
    ] {
        assert!(!text.contains(SENTINEL_KEY));
        assert!(!text.contains(SENTINEL_VALUE));
    }
    assert_eq!(
        block_on(provider.get(SENTINEL_KEY))
            .unwrap()
            .expose_secret(),
        "old"
    );
}

#[test]
fn memory_provider_reports_a_missing_key_as_a_conflict() {
    let provider = MemoryCredentialProvider::new();
    let error = block_on(provider.set_if_equals(
        SENTINEL_KEY,
        &SecretString::new("old"),
        &SecretString::new(SENTINEL_VALUE),
    ))
    .unwrap_err();
    assert!(is_conditional_set_conflict(&error));
    assert!(!block_on(provider.exists(SENTINEL_KEY)).unwrap());
}

#[test]
fn default_body_is_the_not_supported_variant() {
    let provider = Plain;
    assert!(!provider.supports_conditional_set());
    let error = block_on(provider.set_if_equals(
        SENTINEL_KEY,
        &SecretString::new("old"),
        &SecretString::new(SENTINEL_VALUE),
    ))
    .unwrap_err();
    assert_eq!(error, CredentialStoreError::ConditionalSetNotSupported);
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains(SENTINEL_KEY));
        assert!(!text.contains(SENTINEL_VALUE));
    }
}

#[test]
fn errors_are_send_sync_clone() {
    fn assert_traits<T: Send + Sync + Clone>() {}
    assert_traits::<CredentialStoreError>();
}

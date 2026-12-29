//! Key, value and CRUD contract cases.
//!
//! Case names are grouped by prefix: `key_` (the `validate_key` rules through
//! every operation), `crud_` (set, get, delete and exists) and `value_` (values
//! are stored verbatim and never printed). Failure details name operations and
//! error codes only; the fixed `what` labels never repeat a stored value.

use std::future::Future;

use crate::credentials::error::{CredentialErrorCode, CredentialStoreError};
use crate::credentials::key::MAX_KEY_BYTES;
use crate::credentials::provider::{
    ListOptions, is_conditional_set_conflict, is_conditional_set_not_supported,
};
use crate::credentials::secret::SecretString;

use super::harness::{
    CaseFuture, ContractCase, Outcome, Provider, SEED_VALUE, check, expect_code, expect_error,
    succeeds,
};

/// A recognisable value that must never appear in any error or `Debug` output.
const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

/// The key, CRUD and value cases.
pub(super) fn cases() -> Vec<ContractCase> {
    vec![
        ContractCase::new("key_empty", key_empty),
        ContractCase::new("key_nul", key_nul),
        ContractCase::new("key_too_long", key_too_long),
        ContractCase::new("key_max_length_accepted", key_max_length_accepted),
        ContractCase::new("key_length_counts_bytes", key_length_counts_bytes),
        ContractCase::new("key_slash", key_slash),
        ContractCase::new("key_backslash", key_backslash),
        ContractCase::new("key_dot_segments", key_dot_segments),
        ContractCase::new("key_non_ascii", key_non_ascii),
        ContractCase::new("key_spaces", key_spaces),
        ContractCase::new("crud_set_then_get", crud_set_then_get),
        ContractCase::new("crud_overwrite", crud_overwrite),
        ContractCase::new(
            "crud_delete_then_get_not_found",
            crud_delete_then_get_not_found,
        ),
        ContractCase::new("crud_delete_idempotent", crud_delete_idempotent),
        ContractCase::new("crud_delete_never_set", crud_delete_never_set),
        ContractCase::new("crud_set_after_delete", crud_set_after_delete),
        ContractCase::new("crud_exists", crud_exists),
        ContractCase::new("crud_not_found_shape", crud_not_found_shape),
        ContractCase::new("crud_keys_are_independent", crud_keys_are_independent),
        ContractCase::new(
            "crud_cas_equal_value_succeeds",
            crud_cas_equal_value_succeeds,
        ),
        ContractCase::new(
            "crud_cas_changed_value_conflicts",
            crud_cas_changed_value_conflicts,
        ),
        ContractCase::new(
            "crud_cas_absent_key_conflicts",
            crud_cas_absent_key_conflicts,
        ),
        ContractCase::new("crud_cas_invalid_key", crud_cas_invalid_key),
        ContractCase::new(
            "crud_cas_unadvertised_is_not_supported",
            crud_cas_unadvertised_is_not_supported,
        ),
        ContractCase::new(
            "crud_move_set_if_absent_creates_or_conflicts",
            crud_move_set_if_absent_creates_or_conflicts,
        ),
        ContractCase::new(
            "crud_move_delete_if_equals_removes",
            crud_move_delete_if_equals_removes,
        ),
        ContractCase::new(
            "crud_move_delete_if_equals_conflicts",
            crud_move_delete_if_equals_conflicts,
        ),
        ContractCase::new("crud_move_invalid_key", crud_move_invalid_key),
        ContractCase::new(
            "crud_move_unadvertised_is_not_supported",
            crud_move_unadvertised_is_not_supported,
        ),
        ContractCase::new("value_empty", value_empty),
        ContractCase::new("value_long", value_long),
        ContractCase::new("value_unicode", value_unicode),
        ContractCase::new("value_whitespace", value_whitespace),
        ContractCase::new("value_looks_like_key", value_looks_like_key),
        ContractCase::new("value_secret_equality", value_secret_equality),
        ContractCase::new("value_debug_redacted", value_debug_redacted),
        ContractCase::new(
            "value_no_sentinel_in_error_output",
            value_no_sentinel_in_error_output,
        ),
    ]
}

// ---------------------------------------------------------------- helpers

/// Boxes a case body.
fn boxed(future: impl Future<Output = Outcome> + 'static) -> CaseFuture {
    Box::pin(future)
}

/// Stores `value` under `key`.
async fn put(provider: &Provider, key: &str, value: &str) -> Outcome {
    succeeds("set", provider.set(key, &SecretString::new(value)).await)
}

/// Expects `get(key)` to return exactly `expected`.
async fn holds(provider: &Provider, key: &str, expected: &str, what: &str) -> Outcome {
    let got = succeeds("get", provider.get(key).await)?;
    check(got.expose_secret() == expected, what)
}

/// Expects `get(key)` to be `NotFound` and `exists(key)` to be false.
async fn absent(provider: &Provider, key: &str, what: &str) -> Outcome {
    expect_code(
        "get",
        provider.get(key).await,
        CredentialErrorCode::NotFound,
    )?;
    let present = succeeds("exists", provider.exists(key).await)?;
    check(!present, what)
}

/// Expects `exists(key)` to be `expected`.
async fn exists_is(provider: &Provider, key: &str, expected: bool, what: &str) -> Outcome {
    let present = succeeds("exists", provider.exists(key).await)?;
    check(present == expected, what)
}

/// The contract results for an invalid key through every operation: `set` is
/// `InvalidKey` (and stores nothing), `get` is `NotFound`, `delete` succeeds
/// and `exists` is `Ok(false)`.
async fn invalid_key(provider: &Provider, key: &str) -> Outcome {
    expect_code(
        "set",
        provider.set(key, &SecretString::new(SEED_VALUE)).await,
        CredentialErrorCode::InvalidKey,
    )?;
    expect_code(
        "get",
        provider.get(key).await,
        CredentialErrorCode::NotFound,
    )?;
    succeeds("delete", provider.delete(key).await)?;
    exists_is(provider, key, false, "exists was true for an invalid key").await?;
    let listed = succeeds("list", provider.list(&ListOptions::new()).await)?;
    check(listed.is_empty(), "a rejected set stored a key")
}

/// Every key is valid, stores its own distinct value, reads it back, exists,
/// and is gone after `delete`.
async fn round_trips<S: AsRef<str>>(provider: &Provider, keys: &[S]) -> Outcome {
    for (index, key) in keys.iter().enumerate() {
        put(provider, key.as_ref(), &format!("value-{index}")).await?;
    }
    for (index, key) in keys.iter().enumerate() {
        holds(
            provider,
            key.as_ref(),
            &format!("value-{index}"),
            "a key did not return its own value",
        )
        .await?;
        exists_is(
            provider,
            key.as_ref(),
            true,
            "exists was false for a stored key",
        )
        .await?;
    }
    for key in keys {
        succeeds("delete", provider.delete(key.as_ref()).await)?;
        absent(provider, key.as_ref(), "a key survived delete").await?;
    }
    Ok(())
}

/// Every value is stored verbatim under its own key.
async fn verbatim(provider: &Provider, values: &[&str]) -> Outcome {
    for (index, value) in values.iter().enumerate() {
        put(provider, &format!("verbatim-{index}"), value).await?;
    }
    for (index, value) in values.iter().enumerate() {
        holds(
            provider,
            &format!("verbatim-{index}"),
            value,
            "the stored value changed",
        )
        .await?;
    }
    Ok(())
}

// -------------------------------------------------------------- key_ cases

fn key_empty(provider: Provider) -> CaseFuture {
    boxed(async move { invalid_key(&provider, "").await })
}

fn key_nul(provider: Provider) -> CaseFuture {
    boxed(async move {
        for key in ["\0", "a\0b", "a\0", "\0a"] {
            invalid_key(&provider, key).await?;
        }
        Ok(())
    })
}

/// The provider's key limit ([`CredentialProvider::max_key_bytes`]), checked
/// to be between 1 and [`MAX_KEY_BYTES`].
///
/// [`CredentialProvider::max_key_bytes`]: crate::credentials::CredentialProvider::max_key_bytes
fn key_limit(provider: &Provider) -> Result<usize, String> {
    let limit = provider.max_key_bytes();
    check(
        (1..=MAX_KEY_BYTES).contains(&limit),
        "max_key_bytes is between 1 and MAX_KEY_BYTES",
    )?;
    Ok(limit)
}

fn key_too_long(provider: Provider) -> CaseFuture {
    boxed(async move {
        let limit = key_limit(&provider)?;
        invalid_key(&provider, &"a".repeat(limit.saturating_add(1))).await?;
        invalid_key(&provider, &"a".repeat(MAX_KEY_BYTES + 1)).await?;
        invalid_key(&provider, &"a".repeat(MAX_KEY_BYTES * 2)).await
    })
}

/// A key of exactly the provider's limit round-trips.
fn key_max_length_accepted(provider: Provider) -> CaseFuture {
    boxed(async move {
        let limit = key_limit(&provider)?;
        round_trips(&provider, &["a".repeat(limit)]).await
    })
}

/// The limit counts bytes, not characters.
fn key_length_counts_bytes(provider: Provider) -> CaseFuture {
    boxed(async move {
        let limit = key_limit(&provider)?;
        // Two-byte scalars up to the limit, one ASCII byte for an odd limit.
        let mut at_limit = "\u{e9}".repeat(limit / 2);
        if limit % 2 == 1 {
            at_limit.push('a');
        }
        round_trips(&provider, &[at_limit.as_str()]).await?;
        let over_limit = format!("{at_limit}a");
        invalid_key(&provider, &over_limit).await
    })
}

fn key_slash(provider: Provider) -> CaseFuture {
    boxed(async move { round_trips(&provider, &["a/b", "/", "/a", "a/", "a//b"]).await })
}

fn key_backslash(provider: Provider) -> CaseFuture {
    boxed(async move { round_trips(&provider, &["a\\b", "a/b", "\\", "a\\", "dir\\path"]).await })
}

fn key_dot_segments(provider: Provider) -> CaseFuture {
    boxed(async move {
        round_trips(
            &provider,
            &[".", "..", "...", "a..b", "a/../b", "./a", "a/./b"],
        )
        .await
    })
}

fn key_non_ascii(provider: Provider) -> CaseFuture {
    boxed(async move {
        round_trips(
            &provider,
            &[
                "\u{e9}",
                "e\u{301}",
                "\u{65e5}\u{672c}\u{8a9e}",
                "\u{1f600}",
                "k\u{fc}",
            ],
        )
        .await
    })
}

/// Whitespace is part of the key: nothing is trimmed or collapsed.
fn key_spaces(provider: Provider) -> CaseFuture {
    boxed(async move { round_trips(&provider, &["k", " k", "k ", "a b", " ", "\t", "a\nb"]).await })
}

// ------------------------------------------------------------- crud_ cases

fn crud_set_then_get(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "first").await?;
        holds(&provider, "api", "first", "get returned another value").await
    })
}

fn crud_overwrite(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "first-value").await?;
        put(&provider, "api", "second").await?;
        holds(&provider, "api", "second", "set did not overwrite").await?;
        put(&provider, "api", "").await?;
        holds(&provider, "api", "", "set did not overwrite with empty").await?;
        let listed = succeeds("list", provider.list(&ListOptions::new()).await)?;
        check(listed.len() == 1, "overwrite created a second key")
    })
}

fn crud_delete_then_get_not_found(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "first").await?;
        succeeds("delete", provider.delete("api").await)?;
        absent(&provider, "api", "exists was true after delete").await
    })
}

fn crud_delete_idempotent(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "first").await?;
        succeeds("delete", provider.delete("api").await)?;
        succeeds("second delete", provider.delete("api").await)?;
        succeeds("third delete", provider.delete("api").await)?;
        absent(&provider, "api", "exists was true after delete").await
    })
}

fn crud_delete_never_set(provider: Provider) -> CaseFuture {
    boxed(async move {
        succeeds("delete", provider.delete("never-set").await)?;
        absent(&provider, "never-set", "exists was true for a missing key").await
    })
}

fn crud_set_after_delete(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "first").await?;
        succeeds("delete", provider.delete("api").await)?;
        put(&provider, "api", "again").await?;
        holds(&provider, "api", "again", "set after delete lost the value").await?;
        exists_is(&provider, "api", true, "exists was false after set").await
    })
}

fn crud_exists(provider: Provider) -> CaseFuture {
    boxed(async move {
        exists_is(&provider, "api", false, "exists was true before set").await?;
        put(&provider, "api", "first").await?;
        exists_is(&provider, "api", true, "exists was false after set").await?;
        exists_is(&provider, "other", false, "exists was true for another key").await?;
        succeeds("delete", provider.delete("api").await)?;
        exists_is(&provider, "api", false, "exists was true after delete").await
    })
}

/// A missing key fails with `NotFound` (code `CREDENTIAL_NOT_FOUND`) carrying
/// the requested key.
fn crud_not_found_shape(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "present", "first").await?;
        let error = expect_error("get", provider.get("missing-key").await)?;
        check(
            error.code() == CredentialErrorCode::NotFound,
            "get failed with another code than NotFound",
        )?;
        check(
            error.code().as_str() == "CREDENTIAL_NOT_FOUND",
            "the NotFound code string changed",
        )?;
        check(
            matches!(&error, CredentialStoreError::NotFound { key } if key == "missing-key"),
            "NotFound did not carry the requested key",
        )
    })
}

fn crud_keys_are_independent(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "a", "value-a").await?;
        put(&provider, "b", "value-b").await?;
        holds(
            &provider,
            "a",
            "value-a",
            "a key returned another key's value",
        )
        .await?;
        holds(
            &provider,
            "b",
            "value-b",
            "a key returned another key's value",
        )
        .await?;
        put(&provider, "a", "changed").await?;
        holds(
            &provider,
            "b",
            "value-b",
            "an overwrite changed another key",
        )
        .await?;
        succeeds("delete", provider.delete("a").await)?;
        absent(&provider, "a", "a deleted key survived").await?;
        holds(&provider, "b", "value-b", "a delete removed another key").await
    })
}

// ------------------------------------------------- conditional write cases

/// Runs the conditional-write cases only for providers that advertise
/// `supports_conditional_set`; the others pass them vacuously (and are held
/// to the not-supported answer by `crud_cas_unadvertised_is_not_supported`).
fn advertises(provider: &Provider) -> bool {
    provider.supports_conditional_set()
}

/// Expects a conditional write to fail with the conflict error.
fn expect_conflict(operation: &str, result: Result<(), CredentialStoreError>) -> Outcome {
    let error = expect_error(operation, result)?;
    check(
        is_conditional_set_conflict(&error),
        "a conditional write failed with something other than the conflict error",
    )
}

/// An equal expected value replaces the stored value.
fn crud_cas_equal_value_succeeds(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        let expected = SecretString::new("first");
        let next = SecretString::new("second");
        succeeds(
            "set_if_equals",
            provider.set_if_equals("api", &expected, &next).await,
        )?;
        holds(&provider, "api", "second", "set_if_equals did not write").await?;
        // The replaced value does not match.
        expect_conflict(
            "second set_if_equals",
            provider.set_if_equals("api", &expected, &next).await,
        )?;
        put(&provider, "empty", "").await?;
        succeeds(
            "set_if_equals on an empty value",
            provider
                .set_if_equals("empty", &SecretString::new(""), &next)
                .await,
        )?;
        holds(&provider, "empty", "second", "set_if_equals did not write").await
    })
}

/// A different expected value is a conflict and leaves the value alone.
fn crud_cas_changed_value_conflicts(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        put(&provider, "other", "untouched").await?;
        let next = SecretString::new("second");
        for stale in ["firs", "first ", "First", "", "other"] {
            expect_conflict(
                "set_if_equals",
                provider
                    .set_if_equals("api", &SecretString::new(stale), &next)
                    .await,
            )?;
            holds(&provider, "api", "first", "a conflict changed the value").await?;
        }
        holds(&provider, "other", "untouched", "a conflict changed a key").await
    })
}

/// A missing key is a conflict and is not created.
fn crud_cas_absent_key_conflicts(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises(&provider) {
            return Ok(());
        }
        let next = SecretString::new("second");
        for expected in ["", "first"] {
            expect_conflict(
                "set_if_equals",
                provider
                    .set_if_equals("missing", &SecretString::new(expected), &next)
                    .await,
            )?;
        }
        absent(&provider, "missing", "a conditional write created a key").await?;
        put(&provider, "api", "first").await?;
        succeeds("delete", provider.delete("api").await)?;
        expect_conflict(
            "set_if_equals after delete",
            provider
                .set_if_equals("api", &SecretString::new("first"), &next)
                .await,
        )?;
        absent(&provider, "api", "a conditional write recreated a key").await
    })
}

/// An invalid key is `InvalidKey` and stores nothing.
fn crud_cas_invalid_key(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises(&provider) {
            return Ok(());
        }
        let value = SecretString::new(SEED_VALUE);
        for key in [
            String::new(),
            "a\0b".to_owned(),
            "a".repeat(MAX_KEY_BYTES + 1),
        ] {
            expect_code(
                "set_if_equals",
                provider.set_if_equals(&key, &value, &value).await,
                CredentialErrorCode::InvalidKey,
            )?;
        }
        let listed = succeeds("list", provider.list(&ListOptions::new()).await)?;
        check(
            listed.is_empty(),
            "a rejected conditional write stored a key",
        )
    })
}

/// A provider that does not advertise the capability answers the not-supported
/// error and writes nothing.
fn crud_cas_unadvertised_is_not_supported(provider: Provider) -> CaseFuture {
    boxed(async move {
        if advertises(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        let result = provider
            .set_if_equals(
                "api",
                &SecretString::new("first"),
                &SecretString::new("second"),
            )
            .await;
        let error = expect_error("set_if_equals", result)?;
        check(
            is_conditional_set_not_supported(&error),
            "an unadvertised conditional write did not fail with the not-supported error",
        )?;
        holds(
            &provider,
            "api",
            "first",
            "an unadvertised conditional write wrote",
        )
        .await
    })
}

// ------------------------------------------------- conditional move cases

/// Runs the move cases (`set_if_absent`, `delete_if_equals`) only for
/// providers that advertise `supports_conditional_move`; the others pass them
/// vacuously and are held to the not-supported answer by
/// `crud_move_unadvertised_is_not_supported`.
fn advertises_move(provider: &Provider) -> bool {
    provider.supports_conditional_move()
}

/// `set_if_absent` creates a missing key and conflicts on an existing one
/// without overwriting it.
fn crud_move_set_if_absent_creates_or_conflicts(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises_move(&provider) {
            return Ok(());
        }
        let first = SecretString::new("first");
        let second = SecretString::new("second");
        succeeds("set_if_absent", provider.set_if_absent("api", &first).await)?;
        holds(&provider, "api", "first", "set_if_absent did not write").await?;
        expect_conflict(
            "set_if_absent on an existing key",
            provider.set_if_absent("api", &second).await,
        )?;
        holds(&provider, "api", "first", "a conflict overwrote the value").await?;
        // An existing empty value is still an entry.
        put(&provider, "empty", "").await?;
        expect_conflict(
            "set_if_absent on an empty value",
            provider.set_if_absent("empty", &second).await,
        )?;
        holds(
            &provider,
            "empty",
            "",
            "a conflict overwrote an empty value",
        )
        .await?;
        // A deleted key is absent again.
        succeeds("delete", provider.delete("api").await)?;
        succeeds(
            "set_if_absent after delete",
            provider.set_if_absent("api", &second).await,
        )?;
        holds(&provider, "api", "second", "set_if_absent did not write").await
    })
}

/// `delete_if_equals` removes the key when the value is equal and touches
/// nothing else.
fn crud_move_delete_if_equals_removes(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises_move(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        put(&provider, "other", "first").await?;
        put(&provider, "empty", "").await?;
        succeeds(
            "delete_if_equals",
            provider
                .delete_if_equals("api", &SecretString::new("first"))
                .await,
        )?;
        absent(&provider, "api", "delete_if_equals did not delete").await?;
        holds(
            &provider,
            "other",
            "first",
            "delete_if_equals deleted another key",
        )
        .await?;
        succeeds(
            "delete_if_equals on an empty value",
            provider
                .delete_if_equals("empty", &SecretString::new(""))
                .await,
        )?;
        absent(&provider, "empty", "delete_if_equals did not delete").await?;
        expect_conflict(
            "second delete_if_equals",
            provider
                .delete_if_equals("api", &SecretString::new("first"))
                .await,
        )
    })
}

/// A different expected value or a missing key is a conflict and deletes
/// nothing.
fn crud_move_delete_if_equals_conflicts(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises_move(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        for stale in ["firs", "first ", "First", "", "api"] {
            expect_conflict(
                "delete_if_equals",
                provider
                    .delete_if_equals("api", &SecretString::new(stale))
                    .await,
            )?;
            holds(
                &provider,
                "api",
                "first",
                "a conflict deleted or changed the value",
            )
            .await?;
        }
        for expected in ["", "first"] {
            expect_conflict(
                "delete_if_equals on a missing key",
                provider
                    .delete_if_equals("missing", &SecretString::new(expected))
                    .await,
            )?;
        }
        absent(&provider, "missing", "delete_if_equals created a key").await
    })
}

/// An invalid key is `InvalidKey` for both move operations and stores nothing.
fn crud_move_invalid_key(provider: Provider) -> CaseFuture {
    boxed(async move {
        if !advertises_move(&provider) {
            return Ok(());
        }
        let value = SecretString::new(SEED_VALUE);
        for key in [
            String::new(),
            "a\0b".to_owned(),
            "a".repeat(MAX_KEY_BYTES + 1),
        ] {
            expect_code(
                "set_if_absent",
                provider.set_if_absent(&key, &value).await,
                CredentialErrorCode::InvalidKey,
            )?;
            expect_code(
                "delete_if_equals",
                provider.delete_if_equals(&key, &value).await,
                CredentialErrorCode::InvalidKey,
            )?;
        }
        let listed = succeeds("list", provider.list(&ListOptions::new()).await)?;
        check(
            listed.is_empty(),
            "a rejected conditional move stored a key",
        )
    })
}

/// A provider that does not advertise the capability answers the not-supported
/// error for both operations and changes nothing.
fn crud_move_unadvertised_is_not_supported(provider: Provider) -> CaseFuture {
    boxed(async move {
        if advertises_move(&provider) {
            return Ok(());
        }
        put(&provider, "api", "first").await?;
        let error = expect_error(
            "set_if_absent",
            provider
                .set_if_absent("fresh", &SecretString::new("second"))
                .await,
        )?;
        check(
            is_conditional_set_not_supported(&error),
            "an unadvertised set_if_absent did not fail with the not-supported error",
        )?;
        absent(&provider, "fresh", "an unadvertised set_if_absent wrote").await?;
        let error = expect_error(
            "delete_if_equals",
            provider
                .delete_if_equals("api", &SecretString::new("first"))
                .await,
        )?;
        check(
            is_conditional_set_not_supported(&error),
            "an unadvertised delete_if_equals did not fail with the not-supported error",
        )?;
        holds(
            &provider,
            "api",
            "first",
            "an unadvertised delete_if_equals deleted",
        )
        .await
    })
}

// ------------------------------------------------------------ value_ cases

fn value_empty(provider: Provider) -> CaseFuture {
    boxed(async move {
        verbatim(&provider, &[""]).await?;
        exists_is(
            &provider,
            "verbatim-0",
            true,
            "exists was false for an empty value",
        )
        .await
    })
}

fn value_long(provider: Provider) -> CaseFuture {
    boxed(async move {
        let long = "0123456789abcdef".repeat(4096);
        verbatim(&provider, &[long.as_str()]).await
    })
}

fn value_unicode(provider: Provider) -> CaseFuture {
    boxed(async move {
        verbatim(
            &provider,
            &[
                "h\u{e9}llo w\u{f6}rld",
                "\u{65e5}\u{672c}\u{8a9e} \u{1f600}",
                "e\u{301}",
                "\u{e9}",
            ],
        )
        .await
    })
}

fn value_whitespace(provider: Provider) -> CaseFuture {
    boxed(async move {
        verbatim(
            &provider,
            &[
                "  padded \t",
                " ",
                "\n",
                "line one\r\nline two\n",
                "\n\n x \n",
            ],
        )
        .await
    })
}

/// A value that spells another key is still just a value.
fn value_looks_like_key(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "a", "b").await?;
        put(&provider, "b", "a").await?;
        put(&provider, "c", "a/b").await?;
        holds(&provider, "a", "b", "a value naming a key was resolved").await?;
        holds(&provider, "b", "a", "a value naming a key was resolved").await?;
        holds(&provider, "c", "a/b", "a value naming a key was resolved").await
    })
}

fn value_secret_equality(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", "alpha").await?;
        let got = succeeds("get", provider.get("api").await)?;
        check(
            got == SecretString::new("alpha"),
            "the returned secret is not equal to the stored one",
        )?;
        for other in ["alph", "alphab", "alphA", "alpha ", ""] {
            check(
                got != SecretString::new(other),
                "the returned secret equals a different value",
            )?;
        }
        Ok(())
    })
}

fn value_debug_redacted(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "api", SENTINEL).await?;
        let got = succeeds("get", provider.get("api").await)?;
        check(
            !format!("{got:?}").contains(SENTINEL) && !format!("{got:#?}").contains(SENTINEL),
            "the Debug output of a returned secret contains the value",
        )
    })
}

/// No error or `Debug` output of the provider contains a stored value.
fn value_no_sentinel_in_error_output(provider: Provider) -> CaseFuture {
    boxed(async move {
        put(&provider, "present", SENTINEL).await?;
        let sentinel = SecretString::new(SENTINEL);
        let mut errors = vec![expect_error("get", provider.get("missing").await)?];
        for key in [
            String::new(),
            "a\0".to_owned(),
            "a".repeat(MAX_KEY_BYTES + 1),
        ] {
            errors.push(expect_error("set", provider.set(&key, &sentinel).await)?);
        }
        for error in &errors {
            check(
                !error.to_string().contains(SENTINEL)
                    && !format!("{error:?}").contains(SENTINEL)
                    && !format!("{error:#?}").contains(SENTINEL),
                "an error output contains a stored value",
            )?;
        }
        let options = ListOptions::new().with_prefix("pre").with_limit(1);
        check(
            !format!("{options:?}").contains(SENTINEL),
            "the Debug output of ListOptions contains a stored value",
        )?;
        let listed = succeeds("list", provider.list(&ListOptions::new()).await)?;
        check(
            !listed.iter().any(|key| key.contains(SENTINEL))
                && !format!("{listed:?}").contains(SENTINEL),
            "list output contains a stored value",
        )
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::ready;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::credentials::key::validate_key;
    use crate::credentials::provider::{
        CredentialFuture, CredentialProvider, conditional_set_conflict,
    };
    use crate::credentials::testing::harness::{
        ContractFailure, CredentialProviderFactory, block_on, run_cases, run_provider_case,
    };

    /// The one property a [`LocalProvider`] violates.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Defect {
        None,
        AcceptsInvalidKeys,
        RejectsMaxKey,
        CountsCharsNotBytes,
        /// Advertises a key limit of 0.
        ClaimsNoKeyLimit,
        /// Advertises a smaller key limit than it enforces.
        LimitNotEnforced,
        TrimsKeys,
        BackslashToSlash,
        RejectsSlash,
        RejectsDotSegments,
        SetIgnored,
        SetAfterDeleteIgnored,
        AsciiOnlyKeys,
        GetMissingOk,
        WrongNotFoundCode,
        WrongNotFoundKey,
        DeleteNotIdempotent,
        ExistsAlwaysTrue,
        OverwriteKeepsFirst,
        DeleteClearsAll,
        TrimsValue,
        EmptyValueDeletes,
        TruncatesValue,
        AsciiOnlyValues,
        DereferencesValue,
        LeaksValueInError,
        CasIgnoresExpected,
        CasCreatesAbsent,
        CasWrongConflictError,
        CasInvalidKeyAccepted,
        CasUnadvertisedWrites,
        CasNeverWrites,
        MoveAbsentOverwrites,
        MoveNeverCreates,
        MoveDeleteIgnoresExpected,
        MoveDeleteNeverDeletes,
        MoveDeleteMissingOk,
        MoveWrongConflictError,
        MoveInvalidKeyAccepted,
        MoveUnadvertisedActs,
    }

    const ALL_DEFECTS: [Defect; 40] = [
        Defect::None,
        Defect::AcceptsInvalidKeys,
        Defect::RejectsMaxKey,
        Defect::CountsCharsNotBytes,
        Defect::ClaimsNoKeyLimit,
        Defect::LimitNotEnforced,
        Defect::TrimsKeys,
        Defect::BackslashToSlash,
        Defect::RejectsSlash,
        Defect::RejectsDotSegments,
        Defect::SetIgnored,
        Defect::SetAfterDeleteIgnored,
        Defect::AsciiOnlyKeys,
        Defect::GetMissingOk,
        Defect::WrongNotFoundCode,
        Defect::WrongNotFoundKey,
        Defect::DeleteNotIdempotent,
        Defect::ExistsAlwaysTrue,
        Defect::OverwriteKeepsFirst,
        Defect::DeleteClearsAll,
        Defect::TrimsValue,
        Defect::EmptyValueDeletes,
        Defect::TruncatesValue,
        Defect::AsciiOnlyValues,
        Defect::DereferencesValue,
        Defect::LeaksValueInError,
        Defect::CasIgnoresExpected,
        Defect::CasCreatesAbsent,
        Defect::CasWrongConflictError,
        Defect::CasInvalidKeyAccepted,
        Defect::CasUnadvertisedWrites,
        Defect::CasNeverWrites,
        Defect::MoveAbsentOverwrites,
        Defect::MoveNeverCreates,
        Defect::MoveDeleteIgnoresExpected,
        Defect::MoveDeleteNeverDeletes,
        Defect::MoveDeleteMissingOk,
        Defect::MoveWrongConflictError,
        Defect::MoveInvalidKeyAccepted,
        Defect::MoveUnadvertisedActs,
    ];

    /// The limit `Defect::LimitNotEnforced` advertises (odd, so the byte
    /// case pads with one ASCII byte).
    const CLAIMED_LIMIT: usize = 101;

    /// A map-backed provider with at most one deliberate defect.
    struct LocalProvider {
        defect: Defect,
        map: Mutex<BTreeMap<String, SecretString>>,
        last: Mutex<String>,
        deleted: Mutex<Vec<String>>,
    }

    impl LocalProvider {
        fn new(defect: Defect) -> Self {
            Self {
                defect,
                map: Mutex::new(BTreeMap::new()),
                last: Mutex::new(String::new()),
                deleted: Mutex::new(Vec::new()),
            }
        }

        fn check_key(&self, key: &str) -> Result<(), CredentialStoreError> {
            match self.defect {
                Defect::AcceptsInvalidKeys => Ok(()),
                Defect::RejectsMaxKey if key.len() >= MAX_KEY_BYTES => {
                    Err(CredentialStoreError::InvalidKey { reason: "too long" })
                }
                Defect::CountsCharsNotBytes => {
                    if key.chars().count() > MAX_KEY_BYTES {
                        Err(CredentialStoreError::InvalidKey { reason: "too long" })
                    } else if key.is_empty() || key.contains('\0') {
                        validate_key(key)
                    } else {
                        Ok(())
                    }
                }
                Defect::AsciiOnlyKeys if !key.is_ascii() => {
                    Err(CredentialStoreError::InvalidKey { reason: "empty" })
                }
                Defect::RejectsSlash if key.contains('/') => {
                    Err(CredentialStoreError::InvalidKey { reason: "empty" })
                }
                Defect::RejectsDotSegments if key == "." || key.contains("..") => {
                    Err(CredentialStoreError::InvalidKey { reason: "empty" })
                }
                _ => validate_key(key),
            }
        }

        fn rewrite_key(&self, key: &str) -> String {
            match self.defect {
                Defect::TrimsKeys => key.trim().to_owned(),
                Defect::BackslashToSlash => key.replace('\\', "/"),
                _ => key.to_owned(),
            }
        }

        fn store(&self, key: &str, value: &SecretString) {
            let key = self.rewrite_key(key);
            if self.defect == Defect::SetIgnored
                || (self.defect == Defect::SetAfterDeleteIgnored
                    && self.deleted.lock().unwrap().contains(&key))
            {
                return;
            }
            let text = value.expose_secret();
            *self.last.lock().unwrap() = text.to_owned();
            let stored = match self.defect {
                Defect::TrimsValue => text.trim().to_owned(),
                Defect::TruncatesValue => text.chars().take(1024).collect(),
                Defect::AsciiOnlyValues => text
                    .chars()
                    .map(|c| if c.is_ascii() { c } else { '?' })
                    .collect(),
                _ => text.to_owned(),
            };
            let mut map = self.map.lock().unwrap();
            match self.defect {
                Defect::EmptyValueDeletes if text.is_empty() => {
                    map.remove(&key);
                }
                Defect::OverwriteKeepsFirst => {
                    map.entry(key).or_insert_with(|| SecretString::new(stored));
                }
                _ => {
                    map.insert(key, SecretString::new(stored));
                }
            }
        }

        fn move_conflict(&self, key: &str) -> CredentialStoreError {
            if self.defect == Defect::MoveWrongConflictError {
                CredentialStoreError::NotFound {
                    key: key.to_owned(),
                }
            } else {
                conditional_set_conflict()
            }
        }

        fn missing(&self, key: &str) -> CredentialStoreError {
            match self.defect {
                Defect::WrongNotFoundCode => CredentialStoreError::StoreFailure {
                    operation: "get",
                    backend_code: None,
                },
                Defect::WrongNotFoundKey => CredentialStoreError::NotFound { key: String::new() },
                Defect::LeaksValueInError => CredentialStoreError::NotFound {
                    key: self.last.lock().unwrap().clone(),
                },
                _ => CredentialStoreError::NotFound {
                    key: key.to_owned(),
                },
            }
        }
    }

    impl CredentialProvider for LocalProvider {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            let lookup = self.rewrite_key(key);
            let stored = {
                let map = self.map.lock().unwrap();
                map.get(&lookup).map(|value| {
                    if self.defect == Defect::DereferencesValue
                        && let Some(inner) = map.get(value.expose_secret())
                    {
                        return inner.clone();
                    }
                    value.clone()
                })
            };
            let result = match stored {
                Some(value) => Ok(value),
                None if self.defect == Defect::GetMissingOk => Ok(SecretString::new("")),
                None => Err(self.missing(key)),
            };
            Box::pin(ready(result))
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            let result = self.check_key(key).map(|()| self.store(key, value));
            Box::pin(ready(result))
        }

        fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
            let lookup = self.rewrite_key(key);
            let result = {
                let mut map = self.map.lock().unwrap();
                match self.defect {
                    Defect::DeleteClearsAll => {
                        map.clear();
                        Ok(())
                    }
                    Defect::DeleteNotIdempotent => {
                        map.remove(&lookup).map(|_| ()).ok_or_else(|| {
                            CredentialStoreError::NotFound {
                                key: key.to_owned(),
                            }
                        })
                    }
                    Defect::SetAfterDeleteIgnored => {
                        map.remove(&lookup);
                        self.deleted.lock().unwrap().push(lookup);
                        Ok(())
                    }
                    _ => {
                        map.remove(&lookup);
                        Ok(())
                    }
                }
            };
            Box::pin(ready(result))
        }

        fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            let prefix = options.prefix.as_deref().unwrap_or("");
            let keys = self
                .map
                .lock()
                .unwrap()
                .keys()
                .filter(|key| key.starts_with(prefix))
                .skip(options.skip)
                .take(options.limit.unwrap_or(usize::MAX))
                .cloned()
                .collect();
            Box::pin(ready(Ok(keys)))
        }

        fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
            if self.defect == Defect::ExistsAlwaysTrue {
                return Box::pin(ready(Ok(true)));
            }
            Box::pin(async move {
                match self.get(key).await {
                    Ok(_) => Ok(true),
                    Err(CredentialStoreError::NotFound { .. }) => Ok(false),
                    Err(error) => Err(error),
                }
            })
        }

        fn max_key_bytes(&self) -> usize {
            match self.defect {
                Defect::ClaimsNoKeyLimit => 0,
                Defect::LimitNotEnforced => CLAIMED_LIMIT,
                _ => MAX_KEY_BYTES,
            }
        }

        fn supports_conditional_set(&self) -> bool {
            self.defect != Defect::CasUnadvertisedWrites
        }

        fn set_if_equals<'a>(
            &'a self,
            key: &'a str,
            expected: &'a SecretString,
            value: &'a SecretString,
        ) -> CredentialFuture<'a, ()> {
            let valid = if self.defect == Defect::CasInvalidKeyAccepted {
                Ok(())
            } else {
                self.check_key(key)
            };
            let result = valid.and_then(|()| {
                let mut map = self.map.lock().unwrap();
                let current = map.get(key).cloned();
                let matches = match (&current, self.defect) {
                    (_, Defect::CasIgnoresExpected | Defect::CasUnadvertisedWrites) => true,
                    (None, Defect::CasCreatesAbsent) => true,
                    (Some(current), _) => current == expected,
                    (None, _) => false,
                };
                if matches && self.defect == Defect::CasNeverWrites {
                    Ok(())
                } else if matches {
                    map.insert(key.to_owned(), value.clone());
                    Ok(())
                } else if self.defect == Defect::CasWrongConflictError {
                    Err(CredentialStoreError::NotFound {
                        key: key.to_owned(),
                    })
                } else {
                    Err(conditional_set_conflict())
                }
            });
            Box::pin(ready(result))
        }

        fn supports_conditional_move(&self) -> bool {
            self.defect != Defect::MoveUnadvertisedActs
        }

        fn set_if_absent<'a>(
            &'a self,
            key: &'a str,
            value: &'a SecretString,
        ) -> CredentialFuture<'a, ()> {
            let valid = if self.defect == Defect::MoveInvalidKeyAccepted {
                Ok(())
            } else {
                self.check_key(key)
            };
            let result = valid.and_then(|()| {
                let mut map = self.map.lock().unwrap();
                let exists = map.contains_key(key);
                if exists && self.defect != Defect::MoveAbsentOverwrites {
                    return Err(self.move_conflict(key));
                }
                if self.defect != Defect::MoveNeverCreates {
                    map.insert(key.to_owned(), value.clone());
                }
                Ok(())
            });
            Box::pin(ready(result))
        }

        fn delete_if_equals<'a>(
            &'a self,
            key: &'a str,
            expected: &'a SecretString,
        ) -> CredentialFuture<'a, ()> {
            let valid = if self.defect == Defect::MoveInvalidKeyAccepted {
                Ok(())
            } else {
                self.check_key(key)
            };
            let result = valid.and_then(|()| {
                let mut map = self.map.lock().unwrap();
                let current = map.get(key).cloned();
                match current {
                    None if self.defect == Defect::MoveDeleteMissingOk => Ok(()),
                    None => Err(self.move_conflict(key)),
                    Some(current)
                        if current == *expected
                            || matches!(
                                self.defect,
                                Defect::MoveDeleteIgnoresExpected | Defect::MoveUnadvertisedActs
                            ) =>
                    {
                        if self.defect != Defect::MoveDeleteNeverDeletes {
                            map.remove(key);
                        }
                        Ok(())
                    }
                    Some(_) => Err(self.move_conflict(key)),
                }
            });
            Box::pin(ready(result))
        }
    }

    struct DefectFactory(Defect);

    impl CredentialProviderFactory for DefectFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            let provider: Provider = Arc::new(LocalProvider::new(self.0));
            Box::pin(ready(Ok(provider)))
        }
    }

    fn failure_of(defect: Defect, case: &str) -> Option<ContractFailure> {
        block_on(run_provider_case(&DefectFactory(defect), case))
            .unwrap()
            .err()
    }

    /// Every defect and the case that must catch it.
    const CAUGHT_BY: &[(Defect, &str)] = &[
        (Defect::AcceptsInvalidKeys, "key_empty"),
        (Defect::AcceptsInvalidKeys, "key_nul"),
        (Defect::AcceptsInvalidKeys, "key_too_long"),
        (Defect::RejectsMaxKey, "key_max_length_accepted"),
        (Defect::CountsCharsNotBytes, "key_length_counts_bytes"),
        (Defect::ClaimsNoKeyLimit, "key_max_length_accepted"),
        (Defect::LimitNotEnforced, "key_too_long"),
        (Defect::LimitNotEnforced, "key_length_counts_bytes"),
        (Defect::TrimsKeys, "key_spaces"),
        (Defect::BackslashToSlash, "key_backslash"),
        (Defect::RejectsSlash, "key_slash"),
        (Defect::RejectsDotSegments, "key_dot_segments"),
        (Defect::SetIgnored, "crud_set_then_get"),
        (Defect::SetAfterDeleteIgnored, "crud_set_after_delete"),
        (Defect::AsciiOnlyKeys, "key_non_ascii"),
        (Defect::GetMissingOk, "crud_delete_then_get_not_found"),
        (Defect::GetMissingOk, "crud_not_found_shape"),
        (Defect::WrongNotFoundCode, "crud_not_found_shape"),
        (Defect::WrongNotFoundKey, "crud_not_found_shape"),
        (Defect::DeleteNotIdempotent, "crud_delete_idempotent"),
        (Defect::DeleteNotIdempotent, "crud_delete_never_set"),
        (Defect::ExistsAlwaysTrue, "crud_exists"),
        (Defect::OverwriteKeepsFirst, "crud_overwrite"),
        (Defect::DeleteClearsAll, "crud_keys_are_independent"),
        (
            Defect::CasIgnoresExpected,
            "crud_cas_changed_value_conflicts",
        ),
        (Defect::CasCreatesAbsent, "crud_cas_absent_key_conflicts"),
        (
            Defect::CasWrongConflictError,
            "crud_cas_changed_value_conflicts",
        ),
        (Defect::CasInvalidKeyAccepted, "crud_cas_invalid_key"),
        (
            Defect::CasUnadvertisedWrites,
            "crud_cas_unadvertised_is_not_supported",
        ),
        (Defect::CasNeverWrites, "crud_cas_equal_value_succeeds"),
        (
            Defect::MoveAbsentOverwrites,
            "crud_move_set_if_absent_creates_or_conflicts",
        ),
        (
            Defect::MoveNeverCreates,
            "crud_move_set_if_absent_creates_or_conflicts",
        ),
        (
            Defect::MoveWrongConflictError,
            "crud_move_set_if_absent_creates_or_conflicts",
        ),
        (
            Defect::MoveDeleteNeverDeletes,
            "crud_move_delete_if_equals_removes",
        ),
        (
            Defect::MoveDeleteIgnoresExpected,
            "crud_move_delete_if_equals_conflicts",
        ),
        (
            Defect::MoveDeleteMissingOk,
            "crud_move_delete_if_equals_conflicts",
        ),
        (Defect::MoveInvalidKeyAccepted, "crud_move_invalid_key"),
        (
            Defect::MoveUnadvertisedActs,
            "crud_move_unadvertised_is_not_supported",
        ),
        (Defect::TrimsValue, "value_whitespace"),
        (Defect::EmptyValueDeletes, "value_empty"),
        (Defect::TruncatesValue, "value_long"),
        (Defect::AsciiOnlyValues, "value_unicode"),
        (Defect::DereferencesValue, "value_looks_like_key"),
        (
            Defect::LeaksValueInError,
            "value_no_sentinel_in_error_output",
        ),
    ];

    #[test]
    fn a_correct_provider_passes_every_case() {
        let failures = block_on(run_cases(&DefectFactory(Defect::None), &cases())).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn each_defect_is_caught_by_its_case() {
        for (defect, case) in CAUGHT_BY {
            let failure = failure_of(*defect, case);
            assert!(failure.is_some(), "{defect:?} passed {case}");
            assert_eq!(failure.unwrap().case, *case);
        }
    }

    #[test]
    fn case_names_are_unique_and_grouped() {
        let names: Vec<_> = cases().iter().map(|case| case.name).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(names.len(), unique.len());
        assert!(names.iter().all(|name| {
            name.starts_with("key_") || name.starts_with("crud_") || name.starts_with("value_")
        }));
    }

    #[test]
    fn every_case_that_a_provider_can_break_has_a_defect() {
        // `value_debug_redacted` and `value_secret_equality` exercise
        // `SecretString`, which a provider cannot break; the rest need a defect.
        let provider_independent = ["value_debug_redacted", "value_secret_equality"];
        for case in cases() {
            let covered = CAUGHT_BY.iter().any(|(_, name)| *name == case.name);
            assert!(
                covered || provider_independent.contains(&case.name),
                "no defect exercises {}",
                case.name
            );
        }
    }

    #[test]
    fn no_failure_detail_contains_a_stored_value() {
        let stored = [SENTINEL, "h\u{e9}llo", "alpha", "first-value", "value-0"];
        for defect in ALL_DEFECTS {
            let failures = block_on(run_cases(&DefectFactory(defect), &cases())).unwrap();
            for failure in failures {
                for value in stored {
                    assert!(!failure.detail.contains(value), "{defect:?}: {failure}");
                }
            }
        }
    }

    #[test]
    fn a_leaking_provider_is_reported_by_code_only() {
        let failure = failure_of(
            Defect::LeaksValueInError,
            "value_no_sentinel_in_error_output",
        )
        .unwrap();
        assert!(!failure.detail.contains(SENTINEL), "{failure}");
        assert!(failure.detail.contains("stored value"), "{failure}");
    }
}

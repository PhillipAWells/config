//! Runs the reusable provider contract suite against the in-memory provider,
//! the namespaced wrapper, and several deliberately broken providers.

#![cfg(feature = "testing")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::sync::Arc;

use pawells_config::credentials::testing::{
    ContractFailure, CredentialProviderFactory, block_on, provider_cases, run_provider_case,
    run_provider_contract,
};
use pawells_config::credentials::{
    CredentialFuture, CredentialProvider, CredentialStoreError, ListOptions,
    MemoryCredentialProvider, NamespacedCredentialStore, SecretString, validate_key,
};
use pawells_config::credentials::{MAX_KEY_BYTES, MAX_NAMESPACE_BYTES};

type Provider = Arc<dyn CredentialProvider>;

struct MemoryFactory;

impl CredentialProviderFactory for MemoryFactory {
    fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
        let provider: Provider = Arc::new(MemoryCredentialProvider::new());
        Box::pin(std::future::ready(Ok(provider)))
    }
}

struct NamespacedFactory;

impl CredentialProviderFactory for NamespacedFactory {
    fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
        let result =
            NamespacedCredentialStore::new(Arc::new(MemoryCredentialProvider::new()), "ns")
                .map(|store| Arc::new(store) as Provider);
        Box::pin(std::future::ready(result))
    }
}

/// A view under a namespace of `MAX_NAMESPACE_BYTES` bytes: the shortest
/// bare-key limit one level of namespacing allows.
struct WidestNamespaceFactory;

impl CredentialProviderFactory for WidestNamespaceFactory {
    fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
        let result = NamespacedCredentialStore::new(
            Arc::new(MemoryCredentialProvider::new()),
            "n".repeat(MAX_NAMESPACE_BYTES),
        )
        .map(|store| Arc::new(store) as Provider);
        Box::pin(std::future::ready(result))
    }
}

/// A view nested in another view (`outer.inner.<key>`).
struct NestedNamespaceFactory;

impl CredentialProviderFactory for NestedNamespaceFactory {
    fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
        let result =
            NamespacedCredentialStore::new(Arc::new(MemoryCredentialProvider::new()), "outer")
                .and_then(|outer| NamespacedCredentialStore::new(Arc::new(outer), "inner"))
                .map(|store| Arc::new(store) as Provider);
        Box::pin(std::future::ready(result))
    }
}

/// The single way a [`Flawed`] provider departs from the contract.
#[derive(Clone, Copy, Debug)]
enum Flaw {
    UnsortedList,
    NonIdempotentDelete,
    ShortPage,
    LeaksValueInError,
    IgnoresPrefix,
}

/// A memory provider with exactly one defect.
struct Flawed {
    flaw: Flaw,
    inner: MemoryCredentialProvider,
}

impl CredentialProvider for Flawed {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        self.inner.get(key)
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
        if matches!(self.flaw, Flaw::LeaksValueInError) && validate_key(key).is_err() {
            return Box::pin(std::future::ready(Err(CredentialStoreError::NotFound {
                key: value.expose_secret().to_owned(),
            })));
        }
        self.inner.set(key, value)
    }

    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
        if matches!(self.flaw, Flaw::NonIdempotentDelete) {
            return Box::pin(async move {
                if !self.inner.exists(key).await? {
                    return Err(CredentialStoreError::NotFound {
                        key: key.to_owned(),
                    });
                }
                self.inner.delete(key).await
            });
        }
        self.inner.delete(key)
    }

    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        Box::pin(async move {
            match self.flaw {
                Flaw::UnsortedList => {
                    let mut keys = self.inner.list(options).await?;
                    keys.reverse();
                    Ok(keys)
                }
                Flaw::ShortPage => {
                    let mut keys = self.inner.list(options).await?;
                    if keys.len() > 1 {
                        keys.pop();
                    }
                    Ok(keys)
                }
                Flaw::IgnoresPrefix => {
                    let mut all = ListOptions::new().with_skip(options.skip);
                    if let Some(limit) = options.limit {
                        all = all.with_limit(limit);
                    }
                    self.inner.list(&all).await
                }
                Flaw::NonIdempotentDelete | Flaw::LeaksValueInError => {
                    self.inner.list(options).await
                }
            }
        })
    }
}

struct FlawedFactory(Flaw);

impl CredentialProviderFactory for FlawedFactory {
    fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
        let provider: Provider = Arc::new(Flawed {
            flaw: self.0,
            inner: MemoryCredentialProvider::new(),
        });
        Box::pin(std::future::ready(Ok(provider)))
    }
}

fn run_all(factory: &dyn CredentialProviderFactory) -> Vec<ContractFailure> {
    block_on(run_provider_contract(factory)).expect("the harness must not exhaust its poll budget")
}

fn assert_no_failures(failures: &[ContractFailure]) {
    for failure in failures {
        println!("{} => {}", failure.case, failure.detail);
    }
    assert!(failures.is_empty(), "{} case(s) failed", failures.len());
}

fn assert_each_case_passes(factory: &dyn CredentialProviderFactory) {
    let mut failures = Vec::new();
    for case in provider_cases() {
        let outcome = block_on(run_provider_case(factory, case.name))
            .expect("the harness must not exhaust its poll budget");
        match outcome {
            Ok(()) => println!("ok   {}", case.name),
            Err(failure) => {
                println!("FAIL {}", case.name);
                failures.push(failure);
            }
        }
    }
    assert_no_failures(&failures);
}

fn assert_fails_in(flaw: Flaw, group: &str) {
    let failures = run_all(&FlawedFactory(flaw));
    assert!(
        failures
            .iter()
            .any(|failure| failure.case.starts_with(group)),
        "{flaw:?} passed every {group}* case: {failures:?}"
    );
}

#[test]
fn there_are_enough_uniquely_named_cases() {
    let names: Vec<_> = provider_cases().iter().map(|case| case.name).collect();
    assert!(names.len() >= 40, "only {} cases", names.len());
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "case names are not unique");
}

#[test]
fn the_suite_has_58_cases_including_five_conditional_move_cases() {
    let names: Vec<_> = provider_cases().iter().map(|case| case.name).collect();
    assert_eq!(names.len(), 58, "{names:?}");
    let moves = names
        .iter()
        .filter(|name| name.starts_with("crud_move_"))
        .count();
    assert_eq!(moves, 5, "{names:?}");
}

#[test]
fn memory_and_namespaced_providers_advertise_the_conditional_move() {
    let memory = MemoryCredentialProvider::new();
    assert!(memory.supports_conditional_move());
    let namespaced =
        NamespacedCredentialStore::new(Arc::new(MemoryCredentialProvider::new()), "ns").unwrap();
    assert!(namespaced.supports_conditional_move());
}

#[test]
fn memory_provider_passes_the_whole_suite() {
    assert_no_failures(&run_all(&MemoryFactory));
}

#[test]
fn memory_provider_passes_every_case_individually() {
    assert_each_case_passes(&MemoryFactory);
}

#[test]
fn namespaced_store_passes_the_whole_suite() {
    assert_no_failures(&run_all(&NamespacedFactory));
}

#[test]
fn namespaced_store_passes_every_case_individually() {
    assert_each_case_passes(&NamespacedFactory);
}

/// The key-length cases build their keys from `max_key_bytes`, so a view
/// under the longest namespace, and one nested under another, pass in full.
#[test]
fn namespaced_store_under_the_longest_and_a_nested_namespace_passes_the_whole_suite() {
    assert_no_failures(&run_all(&WidestNamespaceFactory));
    assert_no_failures(&run_all(&NestedNamespaceFactory));
}

#[test]
fn namespaced_limits_are_the_root_limit_less_every_prefix() {
    let factory_limit = |factory: &dyn CredentialProviderFactory| {
        block_on(factory.create("limit"))
            .unwrap()
            .unwrap()
            .max_key_bytes()
    };
    assert_eq!(factory_limit(&MemoryFactory), MAX_KEY_BYTES);
    assert_eq!(factory_limit(&NamespacedFactory), MAX_KEY_BYTES - 3);
    assert_eq!(
        factory_limit(&WidestNamespaceFactory),
        MAX_KEY_BYTES - MAX_NAMESPACE_BYTES - 1
    );
    assert_eq!(
        factory_limit(&NestedNamespaceFactory),
        MAX_KEY_BYTES - "outer.inner.".len()
    );
}

#[test]
fn an_unknown_case_name_is_reported_not_passed() {
    let outcome = block_on(run_provider_case(&MemoryFactory, "no_such_case")).unwrap();
    assert_eq!(outcome.unwrap_err().case, "unknown_case");
}

#[test]
fn an_unsorted_list_is_caught() {
    assert_fails_in(Flaw::UnsortedList, "list_");
}

#[test]
fn a_non_idempotent_delete_is_caught() {
    assert_fails_in(Flaw::NonIdempotentDelete, "crud_");
}

#[test]
fn a_short_page_is_caught() {
    assert_fails_in(Flaw::ShortPage, "list_");
}

#[test]
fn an_error_that_leaks_the_value_is_caught() {
    assert_fails_in(Flaw::LeaksValueInError, "value_");
}

#[test]
fn a_prefix_ignoring_list_is_caught() {
    assert_fails_in(Flaw::IgnoresPrefix, "list_");
}

#[test]
fn failure_details_never_repeat_a_leaked_value() {
    let failures = run_all(&FlawedFactory(Flaw::LeaksValueInError));
    assert!(!failures.is_empty());
    for failure in &failures {
        assert!(
            !failure.detail.contains("s3cr3t-sentinel-VALUE"),
            "{failure}"
        );
    }
}

#[test]
fn not_found_messages_escape_and_bound_the_key() {
    let memory: Provider = Arc::new(MemoryCredentialProvider::new());
    let namespaced = NamespacedCredentialStore::new(memory.clone(), "ns").unwrap();
    let forged = "api\nERROR injected line\r\u{1b}[0m";
    let overlong = "k".repeat(5_000);
    for provider in [&memory, &(Arc::new(namespaced) as Provider)] {
        let error = block_on(provider.get(forged)).unwrap().unwrap_err();
        assert_eq!(
            error,
            CredentialStoreError::NotFound {
                key: forged.to_owned()
            }
        );
        let shown = error.to_string();
        assert_eq!(
            shown,
            r#"Credential key "api\nERROR injected line\r\u{1b}[0m" not found."#
        );
        assert!(!shown.contains(['\n', '\r', '\u{1b}']));

        // An invalid (overlong) key is NotFound for `get`; the message is cut.
        let error = block_on(provider.get(&overlong)).unwrap().unwrap_err();
        let shown = error.to_string();
        assert!(shown.len() < 1_100, "{}", shown.len());
        assert!(shown.ends_with("\"... not found."), "{shown}");
    }
}

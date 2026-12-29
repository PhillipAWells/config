//! The suite runner, `ContractFailure` and `block_on`.
//!
//! Everything here reports problems as values: a failed case is a
//! [`ContractFailure`], a future that never completes is a [`HarnessError`].
//! Failure details name the operation and the error code only; they never
//! contain a stored value, a secret or an error text.

use std::fmt;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use thiserror::Error;

use crate::credentials::error::{CredentialErrorCode, CredentialStoreError};
use crate::credentials::provider::{CredentialFuture, CredentialProvider};
use crate::credentials::secret::SecretString;

/// How many times [`block_on`] polls a future before giving up.
///
/// The waker is a no-op, so a future that returns `Pending` is never woken; the
/// budget turns that hang into a [`HarnessError`].
pub const MAX_POLLS: usize = 100_000;

/// The harness itself failed, not the provider under test.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::testing::{HarnessError, MAX_POLLS, block_on};
///
/// let stuck = block_on(std::future::pending::<()>());
/// assert_eq!(stuck, Err(HarnessError::PollBudgetExhausted { polls: MAX_POLLS }));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum HarnessError {
    /// The future was still pending after the poll budget.
    #[error("future still pending after {polls} polls")]
    PollBudgetExhausted {
        /// The number of polls that were made.
        polls: usize,
    },
}

/// Drives a future to completion on the calling thread.
///
/// Polls with a no-op waker (no `unsafe`, no executor) at most [`MAX_POLLS`]
/// times. A future that never becomes ready yields
/// [`HarnessError::PollBudgetExhausted`] instead of hanging the test.
///
/// It suits only futures that complete without an external wakeup, such as
/// in-memory or synchronous-backed providers: the polls run back to back
/// and nothing waits for a wakeup, so a future that waits on I/O, a timer or
/// another thread (a real async provider) can exhaust the budget or pass
/// depending on timing. Drive such a provider on a real executor instead.
///
/// # Errors
///
/// [`HarnessError::PollBudgetExhausted`] when the future is still pending after
/// the budget.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::testing::{HarnessError, block_on};
///
/// assert_eq!(block_on(async { 21 * 2 }), Ok(42));
/// assert!(matches!(
///     block_on(std::future::pending::<()>()),
///     Err(HarnessError::PollBudgetExhausted { .. })
/// ));
/// ```
pub fn block_on<F: Future>(future: F) -> Result<F::Output, HarnessError> {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..MAX_POLLS {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return Ok(output);
        }
    }
    Err(HarnessError::PollBudgetExhausted { polls: MAX_POLLS })
}

/// Supplies a fresh, empty provider for each contract case.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use pawells_config::credentials::CredentialStoreError;
/// use pawells_config::credentials::{CredentialFuture, CredentialProvider};
/// use pawells_config::credentials::testing::{
///     CredentialProviderFactory, HarnessError, block_on, run_provider_contract,
/// };
///
/// struct Unavailable;
///
/// impl CredentialProviderFactory for Unavailable {
///     fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Arc<dyn CredentialProvider>> {
///         Box::pin(std::future::ready(Err(CredentialStoreError::StoreFailure {
///             operation: "create",
///             backend_code: None,
///         })))
///     }
/// }
///
/// // A factory that cannot build a provider fails every case; nothing passes vacuously.
/// let failures = block_on(run_provider_contract(&Unavailable))?;
/// # let _ = failures;
/// # Ok::<(), HarnessError>(())
/// ```
pub trait CredentialProviderFactory {
    /// A fresh, empty provider for one case. `case` is the case name, for
    /// diagnostics and for factories that want one namespace per case.
    ///
    /// # Errors
    ///
    /// A [`CredentialStoreError`] when the provider cannot be created; the case
    /// is then reported as failed.
    fn create<'a>(&'a self, case: &'a str) -> CredentialFuture<'a, Arc<dyn CredentialProvider>>;
}

/// The result of one case body: `Err` carries a value-free failure detail.
pub(crate) type Outcome = Result<(), String>;

/// The boxed (non-`Send`) future of one case body.
pub(crate) type CaseFuture = Pin<Box<dyn Future<Output = Outcome>>>;

/// The provider handed to each case.
pub(crate) type Provider = Arc<dyn CredentialProvider>;

/// A case body: runs against a fresh provider.
type CaseFn = fn(Provider) -> CaseFuture;

/// One named contract case.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::testing::provider_cases;
///
/// let cases = provider_cases();
/// assert!(cases.iter().all(|case| !case.name.is_empty()));
/// ```
#[derive(Clone, Copy)]
pub struct ContractCase {
    /// The unique case name, used in failures and by [`run_provider_case`].
    pub name: &'static str,
    run: CaseFn,
}

impl ContractCase {
    /// Builds a case from its name and body.
    pub(crate) const fn new(name: &'static str, run: CaseFn) -> Self {
        Self { name, run }
    }

    /// Starts the body against `provider`.
    fn start(&self, provider: Provider) -> CaseFuture {
        (self.run)(provider)
    }
}

impl fmt::Debug for ContractCase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContractCase")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// One failed contract case. The detail is value-free.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::testing::ContractFailure;
///
/// let failure = ContractFailure::new("crud_example", "delete failed");
/// assert_eq!(failure.case, "crud_example");
/// assert_eq!(failure.to_string(), "crud_example: delete failed");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContractFailure {
    /// The name of the failed case.
    pub case: &'static str,
    /// What went wrong: operation names and error codes, never values.
    pub detail: String,
}

impl ContractFailure {
    /// A failure of `case` with a value-free `detail`.
    #[must_use]
    pub fn new(case: &'static str, detail: impl Into<String>) -> Self {
        Self {
            case,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for ContractFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.case, self.detail)
    }
}

/// Every contract case: CRUD, then list, in a stable order.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::testing::provider_cases;
///
/// let names: Vec<_> = provider_cases().iter().map(|case| case.name).collect();
/// let mut unique = names.clone();
/// unique.sort_unstable();
/// unique.dedup();
/// assert_eq!(names.len(), unique.len());
/// ```
#[must_use]
pub fn provider_cases() -> Vec<ContractCase> {
    let mut all = super::crud_cases::cases();
    all.extend(super::list_cases::cases());
    all
}

/// Runs every case of [`provider_cases`], each against a fresh provider from
/// `factory`, and returns the failures. An empty result means the provider
/// passes.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::MemoryCredentialProvider;
/// # use std::sync::Arc;
/// # use pawells_config::credentials::{CredentialFuture, CredentialProvider};
/// use pawells_config::credentials::testing::{
///     CredentialProviderFactory, HarnessError, block_on, run_provider_contract,
/// };
///
/// struct Memory;
///
/// impl CredentialProviderFactory for Memory {
///     fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Arc<dyn CredentialProvider>> {
///         let provider: Arc<dyn CredentialProvider> = Arc::new(MemoryCredentialProvider::new());
///         Box::pin(std::future::ready(Ok(provider)))
///     }
/// }
///
/// let failures = block_on(run_provider_contract(&Memory))?;
/// assert!(failures.is_empty(), "{failures:?}");
/// # Ok::<(), HarnessError>(())
/// ```
pub async fn run_provider_contract(
    factory: &dyn CredentialProviderFactory,
) -> Vec<ContractFailure> {
    run_cases(factory, &provider_cases()).await
}

/// Runs the case called `name` against a fresh provider from `factory`.
///
/// # Errors
///
/// The [`ContractFailure`] of the case, or one named `unknown_case` when no
/// case has that name.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use pawells_config::credentials::CredentialStoreError;
/// use pawells_config::credentials::{CredentialFuture, CredentialProvider};
/// use pawells_config::credentials::testing::{
///     CredentialProviderFactory, HarnessError, block_on, run_provider_case,
/// };
///
/// struct Unavailable;
///
/// impl CredentialProviderFactory for Unavailable {
///     fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Arc<dyn CredentialProvider>> {
///         Box::pin(std::future::ready(Err(CredentialStoreError::StoreFailure {
///             operation: "create",
///             backend_code: None,
///         })))
///     }
/// }
///
/// let outcome = block_on(run_provider_case(&Unavailable, "no such case"))?;
/// assert_eq!(outcome.unwrap_err().case, "unknown_case");
/// # Ok::<(), HarnessError>(())
/// ```
pub async fn run_provider_case(
    factory: &dyn CredentialProviderFactory,
    name: &str,
) -> Result<(), ContractFailure> {
    let cases = provider_cases();
    match cases.iter().find(|case| case.name == name) {
        Some(case) => run_case(factory, case).await,
        None => Err(ContractFailure {
            case: "unknown_case",
            detail: "no contract case has the requested name".to_owned(),
        }),
    }
}

/// Runs `cases` and collects the failures.
pub(crate) async fn run_cases(
    factory: &dyn CredentialProviderFactory,
    cases: &[ContractCase],
) -> Vec<ContractFailure> {
    let mut failures = Vec::new();
    for case in cases {
        if let Err(failure) = run_case(factory, case).await {
            failures.push(failure);
        }
    }
    failures
}

/// Runs one case against a fresh provider. The provider is dropped, not
/// closed: its lifetime belongs to the factory.
async fn run_case(
    factory: &dyn CredentialProviderFactory,
    case: &ContractCase,
) -> Result<(), ContractFailure> {
    let fail = |detail: String| ContractFailure {
        case: case.name,
        detail,
    };
    let provider = factory.create(case.name).await.map_err(|error| {
        fail(format!(
            "the factory could not create a provider ({})",
            error.code()
        ))
    })?;
    case.start(provider).await.map_err(fail)
}

/// The value the seed helpers store. Fixed and non-secret.
pub(crate) const SEED_VALUE: &str = "seed-value";

/// Fails with `what` unless `condition` holds.
pub(crate) fn check(condition: bool, what: &str) -> Outcome {
    if condition {
        Ok(())
    } else {
        Err(what.to_owned())
    }
}

/// Unwraps a provider result; a failure reports the operation and the error
/// code only, never the error text (which can carry a key).
pub(crate) fn succeeds<T>(
    operation: &str,
    result: Result<T, CredentialStoreError>,
) -> Result<T, String> {
    result.map_err(|error| format!("{operation} failed with {}", error.code()))
}

/// Expects `result` to fail with `expected`.
pub(crate) fn expect_code<T>(
    operation: &str,
    result: Result<T, CredentialStoreError>,
    expected: CredentialErrorCode,
) -> Outcome {
    match result {
        Ok(_) => Err(format!(
            "{operation} succeeded instead of failing with {expected}"
        )),
        Err(error) if error.code() == expected => Ok(()),
        Err(error) => Err(format!(
            "{operation} failed with {} instead of {expected}",
            error.code()
        )),
    }
}

/// Expects `result` to fail and returns the error.
pub(crate) fn expect_error<T>(
    operation: &str,
    result: Result<T, CredentialStoreError>,
) -> Result<CredentialStoreError, String> {
    match result {
        Ok(_) => Err(format!("{operation} succeeded instead of failing")),
        Err(error) => Ok(error),
    }
}

/// `count` distinct, ascending keys `<prefix>000`, `<prefix>001`, ...
///
/// The zero padding (three digits) keeps string order equal to numeric order
/// for `count <= 1000`.
pub(crate) fn key_set(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:03}"))
        .collect()
}

/// Stores [`SEED_VALUE`] under every key, in the order given.
pub(crate) async fn seed<S: AsRef<str>>(provider: &Provider, keys: &[S]) -> Outcome {
    let value = SecretString::new(SEED_VALUE);
    for key in keys {
        succeeds("seeding set", provider.set(key.as_ref(), &value).await)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::{pending, ready};
    use std::sync::Mutex;

    use super::*;
    use crate::credentials::provider::ListOptions;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

    /// A correct map-backed provider.
    #[derive(Default)]
    struct MapProvider {
        map: Mutex<BTreeMap<String, SecretString>>,
    }

    impl CredentialProvider for MapProvider {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            let found = self.map.lock().unwrap().get(key).cloned();
            Box::pin(ready(found.ok_or_else(|| CredentialStoreError::NotFound {
                key: key.to_owned(),
            })))
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            self.map
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.clone());
            Box::pin(ready(Ok(())))
        }

        fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
            self.map.lock().unwrap().remove(key);
            Box::pin(ready(Ok(())))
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
    }

    /// A provider whose every operation fails, with a key that is a sentinel.
    struct BrokenProvider;

    impl CredentialProvider for BrokenProvider {
        fn get<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, SecretString> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }

        fn set<'a>(&'a self, _key: &'a str, _value: &'a SecretString) -> CredentialFuture<'a, ()> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }

        fn delete<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, ()> {
            Box::pin(ready(Ok(())))
        }

        fn list<'a>(&'a self, _options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            Box::pin(ready(Ok(Vec::new())))
        }
    }

    struct MapFactory;

    impl CredentialProviderFactory for MapFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            let provider: Provider = Arc::new(MapProvider::default());
            Box::pin(ready(Ok(provider)))
        }
    }

    struct BrokenFactory;

    impl CredentialProviderFactory for BrokenFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            let provider: Provider = Arc::new(BrokenProvider);
            Box::pin(ready(Ok(provider)))
        }
    }

    struct FailingFactory;

    impl CredentialProviderFactory for FailingFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            Box::pin(ready(Err(CredentialStoreError::StoreFailure {
                operation: "create",
                backend_code: Some("UNAVAILABLE"),
            })))
        }
    }

    fn passing_case(provider: Provider) -> CaseFuture {
        Box::pin(async move {
            succeeds(
                "set",
                provider.set("api", &SecretString::new(SENTINEL)).await,
            )?;
            let value = succeeds("get", provider.get("api").await)?;
            check(
                value.expose_secret() == SENTINEL,
                "get returned another value",
            )
        })
    }

    fn leaking_case(provider: Provider) -> CaseFuture {
        Box::pin(async move {
            succeeds("get", provider.get("api").await)?;
            Ok(())
        })
    }

    fn wrong_code_case(provider: Provider) -> CaseFuture {
        Box::pin(async move {
            expect_code(
                "get",
                provider.get("missing").await,
                CredentialErrorCode::InvalidKey,
            )
        })
    }

    #[test]
    fn case_names_are_unique() {
        let mut names: Vec<_> = provider_cases().iter().map(|case| case.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn unknown_case_is_a_failure_named_unknown_case() {
        let outcome = block_on(run_provider_case(&MapFactory, "nope")).unwrap();
        assert_eq!(outcome.unwrap_err().case, "unknown_case");
    }

    #[test]
    fn a_correct_provider_passes_a_case() {
        let cases = [ContractCase::new("passes", passing_case)];
        let failures = block_on(run_cases(&MapFactory, &cases)).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn a_failing_factory_fails_every_case() {
        let cases = [
            ContractCase::new("first", passing_case),
            ContractCase::new("second", passing_case),
        ];
        let failures = block_on(run_cases(&FailingFactory, &cases)).unwrap();
        assert_eq!(failures.len(), cases.len());
        assert!(
            failures
                .iter()
                .all(|failure| failure.detail.contains("STORE_FAILURE"))
        );
        let provider_cases = provider_cases();
        let all = block_on(run_provider_contract(&FailingFactory)).unwrap();
        assert_eq!(all.len(), provider_cases.len());
    }

    #[test]
    fn a_broken_provider_is_reported_without_repeating_the_error_text() {
        let cases = [
            ContractCase::new("leaks", leaking_case),
            ContractCase::new("wrong_code", wrong_code_case),
            ContractCase::new("passes", passing_case),
        ];
        let failures = block_on(run_cases(&BrokenFactory, &cases)).unwrap();
        assert_eq!(failures.len(), 3);
        let leaks = failures.first().unwrap();
        assert_eq!(leaks.case, "leaks");
        assert!(leaks.detail.contains("CREDENTIAL_NOT_FOUND"), "{leaks}");
        for failure in &failures {
            assert!(!failure.detail.contains(SENTINEL), "{failure}");
            assert!(!failure.to_string().contains(SENTINEL));
        }
    }

    #[test]
    fn expect_code_distinguishes_success_wrong_code_and_right_code() {
        let right = Err::<(), _>(CredentialStoreError::InvalidKey { reason: "empty" });
        assert_eq!(
            expect_code("set", right, CredentialErrorCode::InvalidKey),
            Ok(())
        );
        let wrong = Err::<(), _>(CredentialStoreError::InvalidKey { reason: "empty" });
        let detail = expect_code("set", wrong, CredentialErrorCode::NotFound).unwrap_err();
        assert!(detail.contains("INVALID_KEY") && detail.contains("CREDENTIAL_NOT_FOUND"));
        let detail = expect_code("set", Ok(()), CredentialErrorCode::InvalidKey).unwrap_err();
        assert!(detail.contains("succeeded"));
        assert!(expect_error("get", Ok(())).is_err());
    }

    #[test]
    fn key_set_is_ascending_and_seed_stores_every_key() {
        let keys = key_set("k", 12);
        assert_eq!(keys.len(), 12);
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(sorted, keys);

        let provider: Provider = Arc::new(MapProvider::default());
        block_on(seed(&provider, &keys)).unwrap().unwrap();
        let listed = block_on(provider.list(&ListOptions::new()))
            .unwrap()
            .unwrap();
        assert_eq!(listed, keys);
    }

    #[test]
    fn contract_failure_display_is_case_colon_detail() {
        let failure = ContractFailure {
            case: "crud_example",
            detail: "get failed with CREDENTIAL_NOT_FOUND".to_owned(),
        };
        assert_eq!(
            failure.to_string(),
            "crud_example: get failed with CREDENTIAL_NOT_FOUND"
        );
    }

    #[test]
    fn contract_case_debug_prints_the_name() {
        let case = ContractCase::new("named", passing_case);
        assert!(format!("{case:?}").contains("named"));
    }

    #[test]
    fn block_on_gives_up_on_a_future_that_never_completes() {
        assert_eq!(block_on(async { 7 }), Ok(7));
        assert_eq!(
            block_on(pending::<()>()),
            Err(HarnessError::PollBudgetExhausted { polls: MAX_POLLS })
        );
    }
}

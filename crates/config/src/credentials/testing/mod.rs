//! Reusable provider contract suite, enabled by the `testing` feature.
//!
//! Every provider proves the same contract: implement
//! [`CredentialProviderFactory`] (a fresh, empty provider per case), drive
//! [`run_provider_contract`] with [`block_on`] (or await it on your own runtime)
//! and assert that the returned failures are empty. The suite never panics and
//! never hangs on a future that cannot complete; it returns [`ContractFailure`]
//! and [`HarnessError`] values, and its failure details are value-free
//! (operation names and error codes only).
//!
//! # Examples
//!
//! ```
//! use pawells_config::credentials::testing::provider_cases;
//!
//! // Every case has a unique name that `run_provider_case` accepts.
//! let names: Vec<_> = provider_cases().iter().map(|case| case.name).collect();
//! let mut unique = names.clone();
//! unique.sort_unstable();
//! unique.dedup();
//! assert_eq!(names.len(), unique.len());
//! ```

mod crud_cases;
mod harness;
mod list_cases;

pub use harness::{
    ContractCase, ContractFailure, CredentialProviderFactory, HarnessError, MAX_POLLS, block_on,
    provider_cases, run_provider_case, run_provider_contract,
};

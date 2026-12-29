//! A std-only snapshot of registry activity.
//!
//! [`CredentialStore::stats`](crate::credentials::CredentialStore::stats) returns a
//! [`CredentialStats`]: counts of operations by closed outcome and of failures
//! by [`CredentialErrorCode`]. The counters hold no key, namespace, label or
//! value, so a snapshot can be exported as it is. The crate has no telemetry
//! dependency and no logger; a host reads the snapshot and reports it.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::credentials::error::{CredentialErrorCode, CredentialStoreError};

/// A kind of registry operation counted by [`CredentialStats`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Get,
    Set,
    Delete,
    Exists,
    List,
    Register,
}

impl Op {
    const COUNT: usize = 6;

    const fn index(self) -> usize {
        match self {
            Self::Get => 0,
            Self::Set => 1,
            Self::Delete => 2,
            Self::Exists => 3,
            Self::List => 4,
            Self::Register => 5,
        }
    }
}

/// The live counters of one registry.
pub(crate) struct Counters {
    ok: [AtomicU64; Op::COUNT],
    err: [AtomicU64; Op::COUNT],
    codes: [AtomicU64; CredentialErrorCode::ALL.len()],
}

fn bump(slot: Option<&AtomicU64>) {
    if let Some(counter) = slot {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

fn load(slot: Option<&AtomicU64>) -> u64 {
    slot.map_or(0, |counter| counter.load(Ordering::Relaxed))
}

impl Counters {
    pub(crate) const fn new() -> Self {
        Self {
            ok: [const { AtomicU64::new(0) }; Op::COUNT],
            err: [const { AtomicU64::new(0) }; Op::COUNT],
            codes: [const { AtomicU64::new(0) }; CredentialErrorCode::ALL.len()],
        }
    }

    /// Counts one finished operation and returns the result unchanged.
    pub(crate) fn record<T>(
        &self,
        op: Op,
        result: Result<T, CredentialStoreError>,
    ) -> Result<T, CredentialStoreError> {
        match &result {
            Ok(_) => bump(self.ok.get(op.index())),
            Err(err) => {
                bump(self.err.get(op.index()));
                bump(self.codes.get(err.code().index()));
            }
        }
        result
    }

    pub(crate) fn snapshot(&self) -> CredentialStats {
        let pair = |op: Op| OutcomeCounts {
            ok: load(self.ok.get(op.index())),
            error: load(self.err.get(op.index())),
        };
        let mut errors_by_code = [0; CredentialErrorCode::ALL.len()];
        for (target, source) in errors_by_code.iter_mut().zip(&self.codes) {
            *target = source.load(Ordering::Relaxed);
        }
        CredentialStats {
            gets: pair(Op::Get),
            sets: pair(Op::Set),
            deletes: pair(Op::Delete),
            exists: pair(Op::Exists),
            lists: pair(Op::List),
            registrations: pair(Op::Register),
            errors_by_code,
        }
    }
}

/// Counts of one operation by closed outcome.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::CredentialStore;
///
/// let stats = CredentialStore::new().stats();
/// assert_eq!(stats.gets.ok + stats.gets.error, 0);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutcomeCounts {
    /// Operations that returned `Ok`.
    pub ok: u64,
    /// Operations that returned `Err`.
    pub error: u64,
}

/// A point-in-time copy of a registry's operation counters.
///
/// Counters only grow. `errors_by_code` is aligned with
/// [`CredentialErrorCode::ALL`]. Only the registry's own data shortcuts and
/// registrations are counted; a provider handle taken with
/// [`CredentialStore::provider`](crate::credentials::CredentialStore::provider) is
/// not.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::CredentialErrorCode;
/// use pawells_config::credentials::CredentialStore;
///
/// let store = CredentialStore::new();
/// assert!(store.register_provider_in("a", std::sync::Arc::new(
///     pawells_config::credentials::MemoryCredentialProvider::new(),
/// )).is_ok());
/// let stats = store.stats();
/// assert_eq!(stats.registrations.ok, 1);
/// assert_eq!(stats.errors_by_code.len(), CredentialErrorCode::ALL.len());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CredentialStats {
    /// Default-namespace `get` calls.
    pub gets: OutcomeCounts,
    /// Default-namespace `set` calls.
    pub sets: OutcomeCounts,
    /// Default-namespace `delete` calls.
    pub deletes: OutcomeCounts,
    /// Default-namespace `exists` calls.
    pub exists: OutcomeCounts,
    /// Default-namespace `list` calls.
    pub lists: OutcomeCounts,
    /// Provider registrations.
    pub registrations: OutcomeCounts,
    /// Failures by [`CredentialErrorCode`], in the order of [`CredentialErrorCode::ALL`].
    pub errors_by_code: [u64; CredentialErrorCode::ALL.len()],
}

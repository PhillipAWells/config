//! A std-only snapshot of manager activity.
//!
//! [`ConfigManager::stats`](crate::manager::ConfigManager::stats) returns a
//! [`ConfigStats`]: plain counters of operations by closed outcome and of
//! failures by closed [`ConfigError::kind`]. The counters hold no key name,
//! provider name or value, so a snapshot can be exported as it is. The crate
//! has no telemetry dependency; a host reads the snapshot and reports it.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ConfigError;

/// A kind of manager operation counted by [`ConfigStats`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    /// A typed, untyped or live read.
    Read,
    /// An override or tier write.
    Write,
    /// A key registration.
    Register,
    /// A provider load through `register_provider`.
    ProviderLoad,
}

impl Op {
    const COUNT: usize = 4;

    const fn index(self) -> usize {
        match self {
            Self::Read => 0,
            Self::Write => 1,
            Self::Register => 2,
            Self::ProviderLoad => 3,
        }
    }
}

/// The live counters of one manager.
pub(crate) struct Counters {
    ok: [AtomicU64; Op::COUNT],
    err: [AtomicU64; Op::COUNT],
    kinds: [AtomicU64; ConfigError::KINDS.len()],
    warnings: AtomicU64,
}

fn bump(slot: Option<&AtomicU64>, by: u64) {
    if let Some(counter) = slot {
        counter.fetch_add(by, Ordering::Relaxed);
    }
}

fn read(slot: Option<&AtomicU64>) -> u64 {
    slot.map_or(0, |counter| counter.load(Ordering::Relaxed))
}

impl Counters {
    pub(crate) const fn new() -> Self {
        Self {
            ok: [const { AtomicU64::new(0) }; Op::COUNT],
            err: [const { AtomicU64::new(0) }; Op::COUNT],
            kinds: [const { AtomicU64::new(0) }; ConfigError::KINDS.len()],
            warnings: AtomicU64::new(0),
        }
    }

    /// Counts one finished operation by outcome and, on failure, by error kind.
    pub(crate) fn record<T>(&self, op: Op, result: &Result<T, ConfigError>) {
        match result {
            Ok(_) => bump(self.ok.get(op.index()), 1),
            Err(err) => {
                bump(self.err.get(op.index()), 1);
                let kind = err.kind();
                let position = ConfigError::KINDS.iter().position(|name| *name == kind);
                bump(position.and_then(|index| self.kinds.get(index)), 1);
            }
        }
    }

    /// Counts provider values skipped with a validation warning.
    pub(crate) fn add_warnings(&self, count: usize) {
        bump(
            Some(&self.warnings),
            u64::try_from(count).unwrap_or(u64::MAX),
        );
    }

    pub(crate) fn snapshot(&self) -> ConfigStats {
        let pair = |op: Op| OutcomeCounts {
            ok: read(self.ok.get(op.index())),
            error: read(self.err.get(op.index())),
        };
        let mut errors_by_kind = [0; ConfigError::KINDS.len()];
        for (target, source) in errors_by_kind.iter_mut().zip(&self.kinds) {
            *target = source.load(Ordering::Relaxed);
        }
        ConfigStats {
            reads: pair(Op::Read),
            writes: pair(Op::Write),
            registrations: pair(Op::Register),
            provider_loads: pair(Op::ProviderLoad),
            validation_warnings: self.warnings.load(Ordering::Relaxed),
            errors_by_kind,
        }
    }
}

/// Counts of one operation by closed outcome.
///
/// # Examples
///
/// ```
/// use pawells_config::manager::ConfigManager;
///
/// let stats = ConfigManager::new().stats();
/// assert_eq!(stats.reads.ok + stats.reads.error, 0);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutcomeCounts {
    /// Operations that returned `Ok`.
    pub ok: u64,
    /// Operations that returned `Err`.
    pub error: u64,
}

/// A point-in-time copy of a manager's operation counters.
///
/// Counters only grow; [`ConfigManager::reset`](crate::manager::ConfigManager::reset)
/// does not clear them. `errors_by_kind` is aligned with [`ConfigError::KINDS`].
///
/// # Examples
///
/// ```
/// use pawells_config::error::ConfigError;
/// use pawells_config::manager::ConfigManager;
///
/// let manager = ConfigManager::new();
/// let _ = manager.get_value("MISSING");
/// let stats = manager.stats();
/// assert_eq!(stats.reads.error, 1);
/// let index = ConfigError::KINDS.iter().position(|k| *k == "not_registered");
/// assert_eq!(index.and_then(|i| stats.errors_by_kind.get(i)), Some(&1));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConfigStats {
    /// Typed, untyped and live reads.
    pub reads: OutcomeCounts,
    /// Override and tier writes, including live write-through.
    pub writes: OutcomeCounts,
    /// Key registrations.
    pub registrations: OutcomeCounts,
    /// Provider loads through `register_provider`.
    pub provider_loads: OutcomeCounts,
    /// Provider values skipped because they failed validation.
    pub validation_warnings: u64,
    /// Failures by [`ConfigError::kind`], in the order of [`ConfigError::KINDS`].
    pub errors_by_kind: [u64; ConfigError::KINDS.len()],
}

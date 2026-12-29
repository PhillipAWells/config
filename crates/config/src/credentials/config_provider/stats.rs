//! A std-only snapshot of provider activity.
//!
//! [`CredentialConfigProvider::stats`](crate::credentials::CredentialConfigProvider::stats)
//! returns a [`ProviderStats`]: counts of reads, writes and snapshots by closed
//! outcome and of failures by closed error kind. The counters hold no key,
//! credential key, provider name or value, so a snapshot can be exported as it
//! is. The crate has no telemetry dependency and no logger.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ProviderError;

/// Closed names of the failure kinds, in the order of
/// [`ProviderStats::errors_by_kind`].
pub const ERROR_KINDS: [&str; 6] = [
    "decryption",
    "invalid_key",
    "io",
    "serialization",
    "unsupported",
    "other",
];

/// The position of an error in [`ERROR_KINDS`].
fn kind_index(error: &ProviderError) -> usize {
    match error {
        ProviderError::Decryption => 0,
        ProviderError::InvalidKey { .. } => 1,
        ProviderError::Io { .. } | ProviderError::Backend { .. } => 2,
        ProviderError::Serialization => 3,
        ProviderError::Unsupported { .. } => 4,
        _ => 5,
    }
}

fn bump(slot: Option<&AtomicU64>) {
    if let Some(counter) = slot {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// The live counters of one provider.
pub(crate) struct Counters {
    read_hits: AtomicU64,
    read_misses: AtomicU64,
    read_errors: AtomicU64,
    write_ok: AtomicU64,
    write_errors: AtomicU64,
    snapshot_ok: AtomicU64,
    snapshot_errors: AtomicU64,
    kinds: [AtomicU64; ERROR_KINDS.len()],
}

impl Counters {
    pub(crate) fn new() -> Self {
        Self {
            read_hits: AtomicU64::new(0),
            read_misses: AtomicU64::new(0),
            read_errors: AtomicU64::new(0),
            write_ok: AtomicU64::new(0),
            write_errors: AtomicU64::new(0),
            snapshot_ok: AtomicU64::new(0),
            snapshot_errors: AtomicU64::new(0),
            kinds: [const { AtomicU64::new(0) }; ERROR_KINDS.len()],
        }
    }

    fn kind(&self, error: &ProviderError) {
        bump(self.kinds.get(kind_index(error)));
    }

    /// Counts a read: a hit, a miss (absent or not allowlisted) or an error.
    pub(crate) fn record_read<T>(&self, result: &Result<Option<T>, ProviderError>) {
        match result {
            Ok(Some(_)) => bump(Some(&self.read_hits)),
            Ok(None) => bump(Some(&self.read_misses)),
            Err(error) => {
                bump(Some(&self.read_errors));
                self.kind(error);
            }
        }
    }

    /// Counts a write.
    pub(crate) fn record_write(&self, result: &Result<(), ProviderError>) {
        match result {
            Ok(()) => bump(Some(&self.write_ok)),
            Err(error) => {
                bump(Some(&self.write_errors));
                self.kind(error);
            }
        }
    }

    /// Counts a snapshot call. Its per-key reads are counted as reads, and its
    /// failure kind there, so the kind is not counted again here.
    pub(crate) fn record_snapshot<T>(&self, result: &Result<T, ProviderError>) {
        match result {
            Ok(_) => bump(Some(&self.snapshot_ok)),
            Err(_) => bump(Some(&self.snapshot_errors)),
        }
    }

    pub(crate) fn snapshot(&self) -> ProviderStats {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let mut errors_by_kind = [0; ERROR_KINDS.len()];
        for (target, source) in errors_by_kind.iter_mut().zip(&self.kinds) {
            *target = load(source);
        }
        ProviderStats {
            read_hits: load(&self.read_hits),
            read_misses: load(&self.read_misses),
            read_errors: load(&self.read_errors),
            write_ok: load(&self.write_ok),
            write_errors: load(&self.write_errors),
            snapshot_ok: load(&self.snapshot_ok),
            snapshot_errors: load(&self.snapshot_errors),
            errors_by_kind,
        }
    }
}

/// A point-in-time copy of a provider's counters.
///
/// Counters only grow. `errors_by_kind` is aligned with [`ERROR_KINDS`]. A
/// snapshot call also counts one read per allowlisted key.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use pawells_config::credentials::CredentialConfigProvider;
/// use pawells_config::credentials::MemoryCredentialProvider;
///
/// let provider = CredentialConfigProvider::new(
///     "secrets",
///     Arc::new(MemoryCredentialProvider::new()),
///     "app",
/// )?;
/// let stats = provider.stats();
/// assert_eq!(stats.read_hits + stats.read_misses + stats.read_errors, 0);
/// # Ok::<(), pawells_config::error::ProviderError>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProviderStats {
    /// Reads that returned a value.
    pub read_hits: u64,
    /// Reads of an absent or not allowlisted key.
    pub read_misses: u64,
    /// Reads that failed.
    pub read_errors: u64,
    /// Writes that succeeded.
    pub write_ok: u64,
    /// Writes that failed.
    pub write_errors: u64,
    /// `snapshot` calls that succeeded.
    pub snapshot_ok: u64,
    /// `snapshot` calls that failed.
    pub snapshot_errors: u64,
    /// Read and write failures by kind, in the order of [`ERROR_KINDS`].
    pub errors_by_kind: [u64; ERROR_KINDS.len()],
}

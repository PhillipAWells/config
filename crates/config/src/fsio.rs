//! File-safety helpers shared by the file-backed providers.
//!
//! Rules: reject `..` segments, reject a final component that is a symbolic
//! link, read only regular files, cap reads, and write atomically through a
//! sibling temp file.
//!
//! The symlink rule has a known cost: a file that is itself a symbolic link
//! cannot be read, even when its target is harmless. Kubernetes mounts each
//! key of a secret or config-map volume as such a link (`key ->
//! ..data/key`), so point the provider at the resolved file, or copy it,
//! instead of the link.
//!
//! Residual risk of a crash: a process killed between creating the temp file
//! and the rename leaves the temp sibling (`.<name>.<pid>.<n>.tmp`) behind,
//! holding the full text, secrets of a `Snapshot` included. It is created with
//! the file mode (owner-only by default on unix), but it is not removed by a
//! later run; remove stale `.*.tmp` siblings of a configuration file when
//! recovering from a crash.
//!
//! Residual risk, accepted and documented: the window between the symlink
//! check and the open (check-then-open, TOCTOU) is not closed, because closing
//! it needs `O_NOFOLLOW`, which needs `libc` or `unsafe`, and neither is used.
//! A local attacker who can already write to the directory holding the file can
//! swap in a symlink in that window; keep config directories writable only by
//! their owner. A symlinked ancestor directory is followed.
//!
//! On `wasm32` there is no filesystem: every operation returns
//! [`ProviderError::Io`] with [`ErrorKind::Unsupported`].
//!
//! Errors carry only the path and the [`ErrorKind`], never file content.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ProviderError;

/// Default read cap: 10 MiB.
pub(crate) const DEFAULT_MAX_READ_BYTES: u64 = 10 * 1024 * 1024;

/// Default mode for newly written files (owner read/write). Ignored off unix.
pub(crate) const DEFAULT_FILE_MODE: u32 = 0o600;

/// The bits a file mode may use: permissions plus setuid, setgid and sticky.
const MODE_BITS: u32 = 0o7777;

/// Rejects a file mode with bits above `0o7777`.
pub(crate) fn check_mode(mode: u32) -> Result<u32, ProviderError> {
    if mode & !MODE_BITS == 0 {
        Ok(mode)
    } else {
        Err(ProviderError::InvalidFileMode { mode })
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn io_error(path: &Path, kind: ErrorKind) -> ProviderError {
    ProviderError::Io {
        path: path.to_path_buf(),
        kind,
    }
}

/// Rejects an empty path and any `..` component.
pub(crate) fn check_path(path: &Path) -> Result<(), ProviderError> {
    if path.as_os_str().is_empty() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ProviderError::PathTraversal {
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// Canonicalizes `path` (symlinks resolved), reduced to the `ErrorKind` on
/// failure. Used for containment checks only, never to open a file; only the
/// `env` secret directory needs it.
#[cfg(feature = "env")]
pub(crate) fn canonicalize(path: &Path) -> Result<PathBuf, ErrorKind> {
    fs::canonicalize(path).map_err(|err| err.kind())
}

/// Reads at most `max_bytes` from `path`.
///
/// Returns `Ok(None)` when the file does not exist. A symlink final component
/// is `SymlinkRejected`; anything else that is not a regular file (a
/// directory, a FIFO, a socket or a device, which could block the read or
/// never end) is `Io` with kind `InvalidInput`; a file larger than
/// `max_bytes` is `FileTooLarge`.
pub(crate) fn read_capped(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, ProviderError> {
    check_path(path)?;
    if cfg!(target_arch = "wasm32") {
        return Err(io_error(path, ErrorKind::Unsupported));
    }

    let too_large = || ProviderError::FileTooLarge {
        path: path.to_path_buf(),
        limit: max_bytes,
    };

    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ProviderError::SymlinkRejected {
                    path: path.to_path_buf(),
                });
            }
            if !meta.is_file() {
                return Err(io_error(path, ErrorKind::InvalidInput));
            }
            if meta.len() > max_bytes {
                return Err(too_large());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(io_error(path, err.kind())),
    }

    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(io_error(path, err.kind())),
    };
    let mut bytes = Vec::new();
    // Guard the read itself: the file may grow after the length check.
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| io_error(path, err.kind()))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > max_bytes) {
        return Err(too_large());
    }
    Ok(Some(bytes))
}

/// Writes `bytes` to `path` atomically.
///
/// The data goes to a sibling temp file created with `create_new` and `mode`
/// (unix only; on Windows the file inherits the directory's ACLs), is synced,
/// then renamed over `path`. The temp file is removed on any error, but not
/// after a crash (see the module docs). A symlink at `path` is
/// `SymlinkRejected`; a mode above `0o7777` is `InvalidFileMode`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<(), ProviderError> {
    check_path(path)?;
    check_mode(mode)?;
    if cfg!(target_arch = "wasm32") {
        return Err(io_error(path, ErrorKind::Unsupported));
    }

    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(ProviderError::SymlinkRejected {
                path: path.to_path_buf(),
            });
        }
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(io_error(path, err.kind())),
    }

    let Some(name) = path.file_name() else {
        return Err(io_error(path, ErrorKind::InvalidInput));
    };
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let temp: PathBuf = path.with_file_name(temp_name);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;

    // The file is closed at the end of the block, before the rename.
    let result = {
        let mut file = options
            .open(&temp)
            .map_err(|err| io_error(path, err.kind()))?;
        file.write_all(bytes).and_then(|()| file.sync_all())
    }
    .and_then(|()| fs::rename(&temp, path));
    if let Err(err) = result {
        // Best effort: the original error is the one worth reporting.
        let _ = fs::remove_file(&temp);
        return Err(io_error(path, err.kind()));
    }
    Ok(())
}

/// The scratch directory the unit tests share: `crate::test_support::TempDir`,
/// a unique directory removed on drop.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use crate::test_support::TempDir;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn fresh() -> TempDir {
        TempDir::new("pawells-config-fsio")
    }

    #[test]
    fn missing_file_reads_none() {
        let dir = fresh();
        assert_eq!(
            read_capped(&dir.join("absent"), DEFAULT_MAX_READ_BYTES).unwrap(),
            None
        );
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = fresh();
        let path = dir.join("a.env");
        write_atomic(&path, b"A=1", DEFAULT_FILE_MODE).unwrap();
        assert_eq!(
            read_capped(&path, DEFAULT_MAX_READ_BYTES).unwrap(),
            Some(b"A=1".to_vec())
        );
    }

    #[test]
    fn rename_replaces_existing_file() {
        let dir = fresh();
        let path = dir.join("a.env");
        write_atomic(&path, b"old", DEFAULT_FILE_MODE).unwrap();
        write_atomic(&path, b"new", DEFAULT_FILE_MODE).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
    }

    #[test]
    fn parent_dir_component_rejected() {
        let path = Path::new("a/../b");
        assert!(matches!(
            check_path(path),
            Err(ProviderError::PathTraversal { .. })
        ));
        assert!(matches!(
            read_capped(path, 10),
            Err(ProviderError::PathTraversal { .. })
        ));
        assert!(matches!(
            write_atomic(path, b"", DEFAULT_FILE_MODE),
            Err(ProviderError::PathTraversal { .. })
        ));
        assert!(check_path(Path::new("a/b")).is_ok());
    }

    #[test]
    fn directory_is_not_read() {
        let dir = fresh();
        let sub = dir.join("sub");
        fs::create_dir(&sub).unwrap();
        assert_eq!(
            read_capped(&sub, DEFAULT_MAX_READ_BYTES),
            Err(ProviderError::Io {
                path: sub,
                kind: ErrorKind::InvalidInput
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_rejected_without_blocking() {
        let dir = fresh();
        let fifo = dir.join("pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        // Opening a FIFO for reading would block until a writer appears.
        assert_eq!(
            read_capped(&fifo, DEFAULT_MAX_READ_BYTES),
            Err(ProviderError::Io {
                path: fifo,
                kind: ErrorKind::InvalidInput
            })
        );
    }

    #[test]
    fn mode_bits_above_0o7777_are_rejected() {
        assert_eq!(check_mode(0o600), Ok(0o600));
        assert_eq!(check_mode(0o7777), Ok(0o7777));
        assert_eq!(
            check_mode(0o10000),
            Err(ProviderError::InvalidFileMode { mode: 0o10000 })
        );
        assert_eq!(
            check_mode(u32::MAX),
            Err(ProviderError::InvalidFileMode { mode: u32::MAX })
        );
        let dir = fresh();
        let path = dir.join("a.env");
        assert_eq!(
            write_atomic(&path, b"A=1", 0o100_600),
            Err(ProviderError::InvalidFileMode { mode: 0o100_600 })
        );
        assert!(!path.exists());
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0);
    }

    #[test]
    fn empty_path_rejected() {
        assert!(matches!(
            check_path(Path::new("")),
            Err(ProviderError::PathTraversal { .. })
        ));
    }

    #[test]
    fn oversized_file_is_rejected() {
        let dir = fresh();
        let path = dir.join("big");
        fs::write(&path, b"0123456789").unwrap();
        assert_eq!(
            read_capped(&path, 4),
            Err(ProviderError::FileTooLarge {
                path: path.clone(),
                limit: 4
            })
        );
        assert!(read_capped(&path, 10).unwrap().is_some());
    }

    #[test]
    fn failed_write_leaves_no_temp_file() {
        let dir = fresh();
        // A directory at the destination makes the final rename fail.
        let dest = dir.join("dest");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("keep"), b"x").unwrap();
        assert!(matches!(
            write_atomic(&dest, b"data", DEFAULT_FILE_MODE),
            Err(ProviderError::Io { .. })
        ));
        let names: Vec<_> = fs::read_dir(&*dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("dest")]);
    }

    #[cfg(unix)]
    #[test]
    fn new_file_has_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh();
        let path = dir.join("secret.env");
        write_atomic(&path, b"K=v", DEFAULT_FILE_MODE).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_rejected_on_read_and_write() {
        let dir = fresh();
        let target = dir.join("target");
        fs::write(&target, b"T=1").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(
            read_capped(&link, DEFAULT_MAX_READ_BYTES),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        assert!(matches!(
            write_atomic(&link, b"x", DEFAULT_FILE_MODE),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        assert_eq!(fs::read(&target).unwrap(), b"T=1");
    }
}

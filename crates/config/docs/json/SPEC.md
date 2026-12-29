# JSON file specification

Feature `json`. Shared behaviour (layering, strict validation, errors) is in [core](../core/SPEC.md). The test cases shared with the TypeScript package are in `testdata/vectors/`.

## JsonProvider (feature `json`)

```rust
#[derive(Clone, Debug)]
pub struct JsonProvider { /* name, path, required, file_mode */ }
impl JsonProvider {
    pub fn new(name: impl Into<String>) -> Self;
    pub fn with_path(self, path: impl Into<PathBuf>) -> Result<Self, ProviderError>;
    pub fn with_required(self, required: bool) -> Self;
    pub fn with_file_mode(self, mode: u32) -> Result<Self, ProviderError>;
    pub fn path(&self) -> &Path;
    pub fn save_with(
        &self,
        entries: &[SaveEntry],
        mode: SaveMode,
        path: Option<&Path>,
        file_mode: Option<u32>,
    ) -> Result<(), ProviderError>;
}
```

- `new(name)` reads and writes `<cwd>/config.json` (the relative `config.json` when the working directory cannot be determined), not required, with file mode `0o600`. `with_path` has the same validation as `EnvProvider::with_path`. `with_required(true)` makes a missing file `ProviderError::NotFound`. `with_file_mode` and `save_with` behave as for `EnvProvider`.
- `load` reads the file under the file-safety rules. A missing file is an empty map unless the provider is required. A leading UTF-8 byte order mark is skipped. Invalid JSON is `ProviderError::Parse { line, column }` with no source text. A root that is not an object is also `ProviderError::Parse`, at the line and column (in bytes, after the byte order mark) where the root starts.
- Flattening: one level of nesting becomes `SECTION_FIELD` keys with no case change (`{"DB": {"host": "x"}}` gives `DB_host`). A top-level non-object value keeps its own key. Objects at the third level are dropped and an array that is not a homogeneous scalar array is skipped, both without an error or a warning (the provider has no warning channel); a homogeneous scalar array becomes a list; `null` is `Null`; an integer that fits `i64` is `Int`, a `u64` above `i64::MAX` is `UInt` and any other number is `Float`. A flattened key equal to a literal top-level key, in either order, is `ProviderError::KeyCollision`.
- `save` groups entries by `section` in first-appearance order, with `section == ""` entries as top-level keys in place. A `None` value is omitted, except that `Template` mode writes `null` for every secret entry, with or without a value, so the key stays visible in the template; `Snapshot` mode writes the value. A flat key equal to a section name, in either order, is `KeyCollision`; nothing is written. A later entry for the same section and field replaces the earlier value. An empty document is `{}`. The text is assembled by the crate with tab indentation, one array element per line and no trailing newline, with leaf values and key strings encoded by `serde_json`, so key order never depends on `serde_json` features enabled elsewhere. It is written atomically.
- JSON keeps the types, so a saved file loads back to the same `ConfigValue` for every variant, including `Null`; entries with a `None` value are not written and load back absent.

## File safety

`EnvProvider` and `JsonProvider` share one private helper module with these rules:

- An empty path or a path with a `..` component is `ProviderError::PathTraversal`. The check runs in `with_path`, `save_with` overrides, reads and writes.
- A final path component that is a symbolic link is `ProviderError::SymlinkRejected`, on read and on write. This also rejects harmless links: Kubernetes mounts every key of a secret or config-map volume as a link (`key -> ..data/key`), so point a provider at the resolved file (or a copy), not at the mounted link. An opt-in that accepts a link whose target stays in the same directory does not exist.
- A read accepts only a regular file: a directory, a FIFO, a socket or a device is `ProviderError::Io { kind: InvalidInput, .. }` before the file is opened, so a FIFO at a configuration path cannot block `load`.
- A file larger than 10 MiB is `ProviderError::FileTooLarge { limit: 10485760, .. }`; the length is checked up front and the read itself is capped.
- A write goes to a sibling temp file (`.<name>.<pid>.<counter>.tmp`) opened with `create_new` and the file mode (default `0o600`, unix only), is synced, then renamed over the target. The temp file is removed on failure. A mode with bits above `0o7777` is `ProviderError::InvalidFileMode`. Non-unix targets ignore the mode: on Windows a written file inherits the ACLs of its directory, so a `Snapshot` with secrets is only as private as that directory.
- Residual risk of a crash: a process killed between creating the temp file and the rename leaves the temp sibling behind with the full text, secret values of a `Snapshot` included (owner-only on unix by default). It is not swept by a later save; remove stale `.*.tmp` siblings of a configuration file when recovering from a crash.
- Any other I/O failure is `ProviderError::Io { path, kind }`. On `wasm32-unknown-unknown` there is no file access: every read and write returns `Io` with `ErrorKind::Unsupported`.
- Residual risk, accepted and documented: the window between the symlink check and the open (check then open) is not closed, and a symlinked ancestor directory is followed. Closing the first needs `O_NOFOLLOW`, which needs `libc` or `unsafe`; neither is used. A local attacker who can already write to the directory that holds the file can swap in a symlink in that window, so keep configuration directories writable only by their owner.

## Limits and residual risks

- `JsonProvider` drops third-level objects and mixed arrays without a warning (the provider has no warning channel). See [JsonProvider](#jsonprovider-feature-json).
- A final symlink is always rejected, so Kubernetes secret volumes need the resolved file; there is no same-directory opt-in. See [File safety](#file-safety).
- Another process that can write the directory can replace the file between the check and the open.
- A crash during a save can leave a `.tmp` sibling that holds the saved values; it is not swept by a later save.
- On Windows a written file inherits the ACLs of its directory; keep the directory private.

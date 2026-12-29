# Environment and `.env` specification

Feature `env`. Shared behaviour (layering, strict validation, errors) is in [core](../core/SPEC.md). The test cases shared with the TypeScript package are in `testdata/vectors/`.

## EnvProvider (feature `env`)

```rust
#[derive(Clone, Default, PartialEq, Eq)]
pub enum EnvSource {
    #[default] Process,
    Fixed(BTreeMap<String, String>),
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnvPrecedence {
    FileWins,
    #[default] EnvironmentWins,
}

#[derive(Clone, Debug)]
pub struct EnvProvider { /* name, path, source, file_mode, secret_suffix, secret_keys, secret_dir, secret_pointers_from_file, precedence, environment_only, raw_strings, trim_values, prefixes, allowed_keys */ }
impl EnvProvider {
    pub fn new(name: impl Into<String>) -> Self;
    pub fn with_path(self, path: impl Into<PathBuf>) -> Result<Self, ProviderError>;
    pub fn with_source(self, source: EnvSource) -> Self;
    pub fn with_file_mode(self, mode: u32) -> Result<Self, ProviderError>;
    pub fn with_secret_file_suffix(self, suffix: impl Into<String>) -> Result<Self, ProviderError>;
    pub fn with_secret_keys<I, S>(self, keys: I) -> Self
    where I: IntoIterator<Item = S>, S: Into<String>;
    pub fn with_secret_dir(self, dir: impl Into<PathBuf>) -> Result<Self, ProviderError>;
    pub fn allow_secret_pointers_from_file(self) -> Self;
    pub fn with_precedence(self, precedence: EnvPrecedence) -> Self;
    pub fn environment_only(self) -> Self;
    pub fn raw_strings(self) -> Self;
    pub fn trim_values(self) -> Self;
    pub fn with_prefix(self, prefix: impl Into<String>) -> Self;
    pub fn with_allowed_keys<I, S>(self, keys: I) -> Self
    where I: IntoIterator<Item = S>, S: Into<String>;
    pub fn save_with(
        &self,
        entries: &[SaveEntry],
        mode: SaveMode,
        path: Option<&Path>,
        file_mode: Option<u32>,
    ) -> Result<(), ProviderError>;
}

pub fn parse_dotenv(text: &str) -> BTreeMap<String, String>;
pub fn quote_dotenv_value(value: &str) -> String;
pub fn serialize_value(value: &ConfigValue) -> String;
```

### Construction

- `new(name)` reads and writes `<cwd>/.env` (the relative path `.env` when the working directory cannot be determined, as on wasm32), uses `EnvSource::Process` and file mode `0o600`. It cannot fail.
- `with_path(path)` replaces the path and returns `ProviderError::PathTraversal` for an empty path or a path with a `..` component.
- `with_source` selects where process variables come from. `Process` reads the real environment (variables that are not valid UTF-8 are skipped); `Fixed(map)` uses the map instead; `None` contributes no variables, so only the file does. `Fixed` exists because `std::env::set_var` is `unsafe` in edition 2024. `Debug` for `EnvSource::Fixed` shows variable names only.
- `with_file_mode(mode)` sets the unix permission bits of written files (default `0o600`) and returns `ProviderError::InvalidFileMode` for a mode with bits above `0o7777`; `save_with` checks an override mode the same way. Other targets ignore the mode: on Windows a written file inherits the ACLs of its directory.
- `with_secret_file_suffix(suffix)` returns `ProviderError::InvalidKey` when the suffix is empty or has a character outside `[A-Za-z0-9_]`. `with_secret_keys(keys)` replaces the list of named keys. `with_secret_dir(dir)` confines pointers to `dir` and returns `ProviderError::PathTraversal` for an empty `dir` or one with a `..` component. `allow_secret_pointers_from_file()` lets the `.env` file supply pointers. None of them changes `save`.
- `with_precedence(precedence)` decides which side wins when the source and the `.env` file set the same variable: `EnvPrecedence::FileWins` lets the file override the source, `EnvPrecedence::EnvironmentWins` (the default) keeps the source value and takes from the file only the variables the source does not set. It does not change `save`.
- `with_prefix(prefix)` adds a name prefix and `with_allowed_keys(keys)` replaces a list of exact names; together they form the load filter, off while both are empty. With a filter, `load` keeps only the variables whose name starts with one of the prefixes or equals one of the names, plus the `NAME<suffix>` pointer of a key named by `with_secret_keys` whose `NAME` passes. The filter applies to the source and to the `.env` file, before the merge, trimming and secret resolution; with `EnvSource::Process` the other variables are dropped while the environment is read. Keys keep their full name (the prefix is not stripped). An empty prefix keeps every variable. Neither changes `save`.
- `environment_only()`, `raw_strings()` and `trim_values()` are independent switches, all off by default, that compose with each other and with the secret-file builders. None changes `save`. See [Load](#load).

### Secret files

Resolution runs in `load` after the process variables and the `.env` file are merged and before typing, and only when both a suffix and at least one key are set. For each named key `NAME`, in list order, with a variable `NAME<suffix>`:

- Pointers come from the source. A `NAME<suffix>` of a named key in the `.env` file is dropped before the merge (it is neither resolved nor loaded as a plain variable) unless `allow_secret_pointers_from_file()` is set; then the precedence decides between a source and a file pointer like for any variable. A `NAME<suffix>` of a key that is not named is merged like any variable.

- An empty `NAME<suffix>` is removed and resolves nothing; `NAME` is left as is.
- Otherwise the value is a path. Without `with_secret_dir` it is resolved like any `std::fs` path, so it may name any file the process can read: a relative pointer is relative to the process's current working directory, not to the directory of the `.env` file. With `with_secret_dir(dir)` a relative pointer is joined onto `dir` and the result (or an absolute pointer) must start with `dir` by path components; off wasm32 `dir` and the parent directory of the target are canonicalized and the canonical parent must start with the canonical `dir`, so a symlinked intermediate directory cannot lead outside. A pointer outside `dir` fails with kind `PermissionDenied`; a `dir` or target parent that cannot be canonicalized fails with that I/O kind (`NotFound` when missing). The file is read through `fsio` (`..` and empty paths rejected, symlink final component rejected, cap `DEFAULT_MAX_READ_BYTES` = 10 MiB), decoded as UTF-8 and trimmed of surrounding whitespace. `NAME<suffix>` is removed from the loaded map.
- A non-empty result is loaded as `NAME` with `ConfigValue::String`, never typed, replacing a plain `NAME`. An empty result removes `NAME`.
- A `NAME<suffix>` of a key that is not named is an ordinary typed variable.
- A missing file, a directory, a symlink, a rejected path, an oversize file or invalid UTF-8 fails `load` with `ProviderError::SecretFile { variable, kind }`. `variable` is `NAME<suffix>`; `kind` is the I/O kind, `InvalidInput` for a rejected path or a file that is not a regular file (a directory, a FIFO), `PermissionDenied` for a symlink or a pointer outside the secret directory, `NotFound` for a missing file and `InvalidData` for oversize or non-UTF-8 content. It never carries the pointer value (a pointer set to the secret itself by mistake must not reach a log), file content or the plain variable's value, in `Display` or `Debug`. On `wasm32` a resolved pointer fails with kind `Unsupported`.
- `Debug` of `EnvProvider` prints its settings (name, paths, suffix, key names and filters, and only the variable names of a `Fixed` source); loaded values and file content never appear in any `Debug` or `Display`.

### Load

- `load` collects the variables of the source, then reads the `.env` file (which must be UTF-8: invalid UTF-8 is `ProviderError::Parse { line, column }` at the first invalid byte, column counted in characters, with no text) and merges its entries by the precedence (by default they override the source), then types every value with `parse_env_value` (below). The file is read unless `environment_only()` is set, whatever the source: a missing file contributes nothing and any other read failure propagates. With `environment_only()` no file is opened at all (the path still names the `save` target), so a stray or unreadable file changes nothing and `load` does not fail on wasm32 for any source; a secret-file pointer still reads its file. On wasm32 the file access returns `Unsupported`. With `EnvSource::Fixed` that is treated as no file, so the injected variables still load; with `EnvSource::Process` or `EnvSource::None` the `Unsupported` error propagates and `load` fails there.
- `trim_values()` runs right after the merge, before secret resolution: every value is trimmed of surrounding whitespace (`str::trim`) and a variable that is then empty is removed from the map, so it is absent from the result (`NAME<suffix>` pointers included). Without it, values are loaded as read and an empty value stays an empty string.
- `load_with_text` returns the same values with, for each typed value that does not reproduce its text, the untyped text (after `trim_values`), so the manager can give a `String` key the exact text. `load` drops the text. With `raw_strings()` and for resolved secrets there is nothing to keep, so `text` is `None`.
- `raw_strings()` skips typing: every remaining variable is loaded as `ConfigValue::String` with its text unchanged (`"007"`, `"true"` and `"[1,2]"` stay text). Typed keys convert from the string forms as usual (an `i64` key reads `"007"` as 7). A resolved secret is a `String` in either mode.
- Typing is best effort. If the trimmed text cannot start a JSON literal (it does not start with `{`, `[` or `"`, is not exactly `true`, `false` or `null`, and does not start with an optional `-` and a digit), the value is `String(text)`. Otherwise the untrimmed text is parsed as JSON: a boolean, `null` (to `Null`), a string, a finite number (an integer literal that fits `i64` is `Int`, a `u64` above `i64::MAX` is `UInt`, anything else `Float`) or a homogeneous scalar array (to the matching list; `[]` to `StringList(vec![])`). Objects, mixed or nested arrays, arrays holding `null`, parse failures, non-finite numbers (`1e400`) and top-level numbers that underflow to zero with a non-zero mantissa (`1e-400`) keep the original text as a `String`, untrimmed. A genuine zero (`0`, `0.0`) is numeric.
- `.env` grammar (`parse_dotenv`): split on `\n`, tolerate a trailing `\r`, trim whitespace and a byte order mark; skip blank lines, lines starting with `#` and lines without `=`; split on the first `=`; trim the key, remove a leading lower-case `export` keyword followed by whitespace (`export KEY=v` sets `KEY`; `exported=1` and `export=1` are ordinary keys) and skip an empty key; later duplicates win. A value that starts with `"` or `'` is read to its closing quote (inside `"`, a backslash skips the next character) and accepted when the rest of the line is empty or whitespace followed by `#`. Inside double quotes exactly `\\` and `\"` are unescaped and any other backslash is kept; single-quoted text is literal. Otherwise a value that begins and ends with the same quote is stripped the same way (a lone quote is not a pair), and an unquoted value is cut at its first whitespace character (space, tab or any other Unicode whitespace) followed by `#`, then trimmed; a `#` with no whitespace before it is part of the value (`COLOR=#FF0000`). All slicing is by `char_indices` or `get`.

### Save

- `save` and `save_with` render the file text and write it atomically (see [File safety](#file-safety)). `save_with` overrides the path and the file mode for that call only; `None` keeps the provider's own.
- Per entry: a key that is empty, starts with `#`, or contains `=`, whitespace or a control character is `ProviderError::InvalidKey`; keys are never rewritten. A description becomes a `# text` line (line breaks to spaces, `#` to `(hash)`) before the entry. In `Template` mode a secret entry is written as `KEY=`. Otherwise the value is rendered by `serialize_value` (`Null` or `None` is empty, scalars are their plain text, lists are compact JSON); a result that contains a line feed or a carriage return is `ProviderError::InvalidValue { key }` (the value is never rewritten), and a non-empty result is always wrapped by `quote_dotenv_value` (`\` to `\\`, then `"` to `\"`, inside double quotes); an empty result is the bare `KEY=`. Nothing is written if any entry is invalid. Lines are joined with `\n` with no trailing newline. `Snapshot` mode writes secret values in clear text; the file mode keeps them owner-only by default.
- `quote_dotenv_value` is the exact inverse of the double-quoted branch of `parse_dotenv`, so values containing ` #`, quotes, backslashes or edge spaces read back byte for byte. It does not handle line breaks.
- `serialize_value` is infallible: a non-finite `Float` renders as Rust's `f64` text (`NaN`, `inf`, `-inf`) and a non-finite `FloatList` element as `null`. `ConfigValue` floats are finite by contract and the manager rejects non-finite values before a save, so this only matters for direct calls.

### Round trip

A saved file loads back with the same text for every value. Typing is applied again on load, so the following do not round-trip to the same `ConfigValue`:

- `Null` and `None` are written as `KEY=` and read back as an empty `String`.
- `Float(2.0)` is written as `2` and reads back as `Int(2)`.
- A string that looks like a boolean, a number or a list (`"true"`, `"8080"`, `["a"]`) reads back typed (`Bool`, `Int`, `StringList`). Through the manager a `String` key still receives the written text (the original text of `load_with_text`); a `Text` key renders the typed value (`007` as `7`).
- Objects and mixed arrays stay raw `String`s. A float list that contains `1e-400` inside an array reads back as `FloatList([0.0])`; the underflow guard applies to top-level numbers only. An array that mixes integers and floats widens to `FloatList`.
- Values with line breaks and keys that would not read back (whitespace, control characters, a leading `#`, `=`) are rejected by `save`, so every key and value that is written reads back with the same text.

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

- The environment wins over the `.env` file by default. With `EnvPrecedence::FileWins`, or for a variable that the environment does not set, whoever can write the file supplies the value. `EnvProvider::new` reads `<cwd>/.env`; where the working directory is not trusted, use `environment_only()` or `with_path` to a trusted file, and `with_secret_dir` to confine secret files.
- A relative secret-file pointer resolves against the process working directory, not the `.env` directory. See [Secret files](#secret-files).
- A final symlink is always rejected, so Kubernetes secret volumes need the resolved file; there is no same-directory opt-in. See [File safety](#file-safety).
- The check-then-open window of `with_secret_dir` and of the file checks stays open: another process that can write the directory can replace a file between the check and the open.
- A crash during a save can leave a `.tmp` sibling that holds the saved values; it is not swept by a later save.
- On Windows a written file inherits the ACLs of its directory; keep the directory private.
- A quoted env value loses its quotes through best-effort typing, and a `Text` key renders the typed value (`007` as `7`); a `String` key gets the original text. See [Round trip](#round-trip).

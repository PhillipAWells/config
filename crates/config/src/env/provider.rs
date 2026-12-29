//! The environment-file provider implementation.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::env::parse::{parse_dotenv, push_quoted, serialize_value};
use crate::error::ProviderError;
use crate::fsio::{self, DEFAULT_FILE_MODE, DEFAULT_MAX_READ_BYTES};
use crate::literal::parse_env_value;
use crate::provider::{ConfigProvider, LoadedValue, SaveEntry, SaveMode};
use crate::value::ConfigValue;

/// Treats "file access is unsupported" as "no file" when the variables were
/// injected, so a `Fixed` source still loads on `wasm32`. Every other source,
/// and every other error, passes through.
fn file_unless_unsupported(
    file: Result<Option<Vec<u8>>, ProviderError>,
    injected: bool,
) -> Result<Option<Vec<u8>>, ProviderError> {
    match file {
        Err(ProviderError::Io {
            kind: std::io::ErrorKind::Unsupported,
            ..
        }) if injected => Ok(None),
        other => other,
    }
}

/// Where [`EnvProvider::load`] reads process variables from.
///
/// `Fixed` exists because `std::env::set_var` is `unsafe` in edition 2024, so a
/// test cannot set real variables. `Debug` shows the names of fixed variables
/// only, never their values.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum EnvSource {
    /// The real process environment (non-UTF-8 variables are skipped).
    #[default]
    Process,
    /// A fixed set of variables, used instead of the process environment.
    Fixed(BTreeMap<String, String>),
    /// No variables; only the file contributes.
    None,
}

impl fmt::Debug for EnvSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Process => f.write_str("Process"),
            Self::Fixed(map) => f
                .debug_tuple("Fixed")
                .field(&map.keys().collect::<Vec<_>>())
                .finish(),
            Self::None => f.write_str("None"),
        }
    }
}

/// Which side wins in [`EnvProvider::load`] when a variable is set both by the
/// [`EnvSource`] and by the `.env` file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnvPrecedence {
    /// The `.env` file overrides the source.
    FileWins,
    /// The source wins; the file only adds variables the source does not set
    /// (the default).
    #[default]
    EnvironmentWins,
}

/// A provider that reads the process environment and a `.env` file, and writes
/// `.env` files.
///
/// `load` reads the environment variables first, then the file, which only adds
/// variables the environment does not set unless [`EnvPrecedence::FileWins`] is
/// set; every value is typed with the same best-effort rules as the
/// rest of the crate. A missing file contributes nothing. `save` always
/// double-quotes non-empty values, so a saved file reads back with the same
/// text.
///
/// # Example
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pawells_config::env::{EnvProvider, EnvSource};
/// use pawells_config::error::ProviderError;
/// use pawells_config::provider::ConfigProvider;
/// use pawells_config::value::ConfigValue;
///
/// let mut vars = BTreeMap::new();
/// vars.insert("APP_PORT".to_owned(), "8080".to_owned());
/// // No `.env` file is opened, so no file on disk can change the result.
/// let provider = EnvProvider::new("env")
///     .with_source(EnvSource::Fixed(vars))
///     .environment_only();
/// let loaded = provider.load()?;
/// assert_eq!(loaded.get("APP_PORT"), Some(&ConfigValue::Int(8080)));
/// # Ok::<(), ProviderError>(())
/// ```
#[derive(Clone, Debug)]
pub struct EnvProvider {
    name: String,
    path: PathBuf,
    source: EnvSource,
    file_mode: u32,
    secret_suffix: Option<String>,
    secret_keys: Vec<String>,
    secret_dir: Option<PathBuf>,
    secret_pointers_from_file: bool,
    precedence: EnvPrecedence,
    environment_only: bool,
    raw_strings: bool,
    trim_values: bool,
    prefixes: Vec<String>,
    allowed_keys: Vec<String>,
}

impl EnvProvider {
    /// Creates a provider named `name` for `<cwd>/.env`.
    ///
    /// When the working directory cannot be determined (for example on
    /// `wasm32`), the path is the relative `.env`. The source defaults to the
    /// process environment and the file mode of written files to `0o600`
    /// (ignored off unix).
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        let path = std::env::current_dir()
            .map(|dir| dir.join(".env"))
            .unwrap_or_else(|_| PathBuf::from(".env"));
        Self {
            name: name.into(),
            path,
            source: EnvSource::default(),
            file_mode: DEFAULT_FILE_MODE,
            secret_suffix: None,
            secret_keys: Vec::new(),
            secret_dir: None,
            secret_pointers_from_file: false,
            precedence: EnvPrecedence::EnvironmentWins,
            environment_only: false,
            raw_strings: false,
            trim_values: false,
            prefixes: Vec::new(),
            allowed_keys: Vec::new(),
        }
    }

    /// Sets the `.env` file path.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::PathTraversal`] when the path is empty or has
    /// a `..` component.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Result<Self, ProviderError> {
        let path = path.into();
        fsio::check_path(&path)?;
        self.path = path;
        Ok(self)
    }

    /// Sets where process variables come from.
    #[must_use]
    pub fn with_source(mut self, source: EnvSource) -> Self {
        self.source = source;
        self
    }

    /// Sets the POSIX permission bits of files written by `save` (default
    /// `0o600`). Ignored off unix: on Windows a written file inherits the ACLs
    /// of its directory.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::InvalidFileMode`] when `mode` has bits above
    /// `0o7777`.
    pub fn with_file_mode(mut self, mode: u32) -> Result<Self, ProviderError> {
        self.file_mode = fsio::check_mode(mode)?;
        Ok(self)
    }

    /// Sets the suffix of the variables that point to secret files, for
    /// example `_FILE`.
    ///
    /// Resolution needs the suffix and at least one key named with
    /// [`with_secret_keys`](Self::with_secret_keys). For each named key `NAME`
    /// with a non-empty `NAME<suffix>` variable from the source (or from the
    /// `.env` file after
    /// [`allow_secret_pointers_from_file`](Self::allow_secret_pointers_from_file)),
    /// `load` reads the file that variable names through the same
    /// rules as the `.env` file (no `..` component, no symlink final
    /// component, 10 MiB cap), decodes it as UTF-8, trims surrounding
    /// whitespace and loads the result as `NAME`, always as a
    /// [`ConfigValue::String`] and never typed. It wins over a plain `NAME`.
    /// An empty result leaves `NAME` unset, hiding a plain `NAME` too. The
    /// `NAME<suffix>` entry of a resolved key is not in the loaded map; an
    /// empty `NAME<suffix>` variable is dropped and resolves nothing. A
    /// `NAME<suffix>` entry of a key that is not named stays as an ordinary
    /// variable. A pointer whose file is missing or unusable makes `load`
    /// fail with [`ProviderError::SecretFile`], which names the variable and
    /// never carries the pointer value (on `wasm32` its kind is
    /// `Unsupported`).
    ///
    /// Without [`with_secret_dir`](Self::with_secret_dir) a pointer may name
    /// any file the process can read, and a relative pointer path is resolved
    /// against the process's current working directory, not against the
    /// directory of the `.env` file.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::InvalidKey`] when the suffix is empty or has
    /// a character outside `[A-Za-z0-9_]`.
    pub fn with_secret_file_suffix(
        mut self,
        suffix: impl Into<String>,
    ) -> Result<Self, ProviderError> {
        let suffix = suffix.into();
        if suffix.is_empty()
            || !suffix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(ProviderError::InvalidKey { key: suffix });
        }
        self.secret_suffix = Some(suffix);
        Ok(self)
    }

    /// Names the keys whose `NAME<suffix>` variable may point to a secret
    /// file; see [`with_secret_file_suffix`](Self::with_secret_file_suffix).
    /// Replaces any earlier list.
    #[must_use]
    pub fn with_secret_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.secret_keys = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Confines secret-file pointers to the directory `dir`.
    ///
    /// A relative pointer is joined onto `dir`; an absolute pointer must lie
    /// lexically under it (compared by path components, so give an absolute
    /// `dir` when pointers are absolute). Off `wasm32` the directory and the
    /// parent directory of the target are also canonicalized, and the
    /// canonical parent must lie under the canonical directory, so a
    /// symlinked intermediate directory cannot lead outside it. A pointer
    /// outside the directory fails `load` with [`ProviderError::SecretFile`]
    /// of kind `PermissionDenied`; a directory that does not exist fails it
    /// with kind `NotFound`. Off by default: a pointer may then name any
    /// readable file.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::PathTraversal`] when `dir` is empty or has a
    /// `..` component.
    pub fn with_secret_dir(mut self, dir: impl Into<PathBuf>) -> Result<Self, ProviderError> {
        let dir = dir.into();
        fsio::check_path(&dir)?;
        self.secret_dir = Some(dir);
        Ok(self)
    }

    /// Lets a `NAME<suffix>` pointer of a named secret key come from the
    /// `.env` file.
    ///
    /// Off by default: whoever can write the `.env` file could otherwise load
    /// any readable file into a configuration value. Without this switch a
    /// pointer of a named key in the file is dropped before the merge (not
    /// loaded as a plain variable either), so only a pointer from the source
    /// resolves. A `NAME<suffix>` of a key that is not named stays an
    /// ordinary variable either way.
    #[must_use]
    pub fn allow_secret_pointers_from_file(mut self) -> Self {
        self.secret_pointers_from_file = true;
        self
    }

    /// Sets which side wins in `load` when the source and the `.env` file
    /// set the same variable (default [`EnvPrecedence::EnvironmentWins`]).
    ///
    /// The precedence applies before secret-file resolution, so it also
    /// decides which `NAME<suffix>` pointer is used.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pawells_config::env::{EnvPrecedence, EnvProvider, EnvSource};
    ///
    /// let vars = BTreeMap::from([("API_URL".to_owned(), "https://prod".to_owned())]);
    /// let provider = EnvProvider::new("env")
    ///     .with_source(EnvSource::Fixed(vars))
    ///     .with_precedence(EnvPrecedence::FileWins);
    /// # let _ = provider;
    /// ```
    #[must_use]
    pub fn with_precedence(mut self, precedence: EnvPrecedence) -> Self {
        self.precedence = precedence;
        self
    }

    /// Makes `load` read the variables of the source only: no `.env` file is
    /// opened, whatever the path.
    ///
    /// [`with_path`](Self::with_path) still sets the target of `save`. On
    /// `wasm32` this removes the `Io` failure of kind `Unsupported` that
    /// `load` otherwise returns for any source other than
    /// [`EnvSource::Fixed`]. A `NAME<suffix>` pointer of
    /// [`with_secret_file_suffix`](Self::with_secret_file_suffix) still reads
    /// its file. Off by default.
    #[must_use]
    pub fn environment_only(mut self) -> Self {
        self.environment_only = true;
        self
    }

    /// Makes `load` return every value as a [`ConfigValue::String`], exactly
    /// as read: `"007"` stays `"007"` and `"true"` stays text.
    ///
    /// A typed key still converts from the text (for example an `i64` key
    /// from `"007"`). A value resolved from a secret file is text in either
    /// mode. Off by default (values are typed best-effort).
    ///
    /// Recommended for a provider that supplies secrets: best-effort typing
    /// rewrites text that looks like a JSON literal (`"x"` loses its quotes,
    /// `1.50` becomes `1.5`), and [`Text`](crate::value::Text) cannot undo it.
    #[must_use]
    pub fn raw_strings(mut self) -> Self {
        self.raw_strings = true;
        self
    }

    /// Makes `load` remove surrounding whitespace from every variable, and
    /// treat a variable that is then empty as absent from the loaded map.
    ///
    /// The trim applies before secret-file resolution, so it also applies to
    /// `NAME<suffix>` pointers; the trimmed content of a secret file is
    /// handled as described at
    /// [`with_secret_file_suffix`](Self::with_secret_file_suffix) in every
    /// mode. Off by default (values are loaded as read, empty ones included).
    #[must_use]
    pub fn trim_values(mut self) -> Self {
        self.trim_values = true;
        self
    }

    /// Makes `load` keep only the variables whose name starts with `prefix`
    /// (or with an earlier prefix, or that [`with_allowed_keys`](Self::with_allowed_keys)
    /// names). The prefix stays part of the key: with prefix `APP_` the
    /// variable `APP_PORT` loads as `APP_PORT`.
    ///
    /// Without a filter `load` returns every variable of the source and the
    /// `.env` file, and [`ConfigManager`](crate::manager::ConfigManager) keeps
    /// the values of names no key is registered for until such a key is
    /// registered or the manager is reset. With [`EnvSource::Process`] that is
    /// the whole process environment, including unrelated credentials. A
    /// filter drops the other variables while the source is read, before
    /// they reach the manager.
    ///
    /// The filter applies to the source and the `.env` file alike, before
    /// trimming and secret-file resolution. The `NAME<suffix>` pointer of a
    /// key named by [`with_secret_keys`](Self::with_secret_keys) passes when
    /// `NAME` passes. Each call adds a prefix; an empty prefix keeps every
    /// variable.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pawells_config::env::{EnvProvider, EnvSource};
    /// use pawells_config::error::ProviderError;
    /// use pawells_config::provider::ConfigProvider;
    ///
    /// let vars = BTreeMap::from([
    ///     ("APP_PORT".to_owned(), "8080".to_owned()),
    ///     ("CLOUD_TOKEN".to_owned(), "unrelated".to_owned()),
    /// ]);
    /// let provider = EnvProvider::new("env")
    ///     .with_source(EnvSource::Fixed(vars))
    ///     .environment_only()
    ///     .with_prefix("APP_");
    /// let loaded = provider.load()?;
    /// assert!(loaded.contains_key("APP_PORT"));
    /// assert!(!loaded.contains_key("CLOUD_TOKEN"));
    /// # Ok::<(), ProviderError>(())
    /// ```
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefixes.push(prefix.into());
        self
    }

    /// Makes `load` keep the variables named exactly by `keys`, in addition
    /// to any matching a [`with_prefix`](Self::with_prefix) prefix, and drop
    /// every other variable. Replaces any earlier list; an empty list with no
    /// prefix turns the filter off.
    ///
    /// The filter rules (both sources, `NAME<suffix>` pointers, keys kept
    /// whole) are those of [`with_prefix`](Self::with_prefix).
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pawells_config::env::{EnvProvider, EnvSource};
    /// use pawells_config::error::ProviderError;
    /// use pawells_config::provider::ConfigProvider;
    ///
    /// let vars = BTreeMap::from([
    ///     ("PORT".to_owned(), "8080".to_owned()),
    ///     ("HOME".to_owned(), "/home/user".to_owned()),
    /// ]);
    /// let provider = EnvProvider::new("env")
    ///     .with_source(EnvSource::Fixed(vars))
    ///     .environment_only()
    ///     .with_allowed_keys(["PORT"]);
    /// assert_eq!(provider.load()?.keys().collect::<Vec<_>>(), ["PORT"]);
    /// # Ok::<(), ProviderError>(())
    /// ```
    #[must_use]
    pub fn with_allowed_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_keys = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Writes `entries` like [`ConfigProvider::save`], with per-call overrides.
    ///
    /// `path` replaces the constructor path and `file_mode` replaces the
    /// constructor mode for this call only. Nothing is written if any key is
    /// invalid.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::InvalidKey`] for a key that is empty, starts
    /// with `#`, or contains `=`, whitespace or a control character,
    /// [`ProviderError::InvalidValue`] for a value whose text contains `\n`
    /// or `\r`, [`ProviderError::InvalidFileMode`] for an override mode above
    /// `0o7777`, [`ProviderError::PathTraversal`] for a bad override path,
    /// [`ProviderError::SymlinkRejected`] when the target is a symlink, and
    /// [`ProviderError::Io`] when the write fails.
    pub fn save_with(
        &self,
        entries: &[SaveEntry],
        mode: SaveMode,
        path: Option<&Path>,
        file_mode: Option<u32>,
    ) -> Result<(), ProviderError> {
        let bits = fsio::check_mode(file_mode.unwrap_or(self.file_mode))?;
        let text = render(entries, mode)?;
        fsio::write_atomic(path.unwrap_or(&self.path), text.as_bytes(), bits)
    }
}

/// The value-free error for a secret file: the variable name and a kind only.
fn secret_error(variable: &str, kind: std::io::ErrorKind) -> ProviderError {
    ProviderError::SecretFile {
        variable: variable.to_owned(),
        kind,
    }
}

/// Maps a `fsio` failure on a secret file to the error that names the variable
/// and drops the path, which is the pointer value.
fn secret_file_error(variable: &str, err: &ProviderError) -> ProviderError {
    let kind = match err {
        ProviderError::Io { kind, .. } => *kind,
        ProviderError::PathTraversal { .. } => std::io::ErrorKind::InvalidInput,
        ProviderError::SymlinkRejected { .. } => std::io::ErrorKind::PermissionDenied,
        ProviderError::NotFound { .. } => std::io::ErrorKind::NotFound,
        _ => std::io::ErrorKind::InvalidData,
    };
    secret_error(variable, kind)
}

/// Resolves `pointer` under `root` and checks that it stays inside.
///
/// Rejects `..` lexically, then requires the joined path to start with
/// `root`; off `wasm32` it also requires the canonical parent of the target
/// to start with the canonical root.
fn contained_secret_path(
    variable: &str,
    root: &Path,
    pointer: &Path,
) -> Result<PathBuf, ProviderError> {
    fsio::check_path(pointer).map_err(|err| secret_file_error(variable, &err))?;
    let target = root.join(pointer);
    if !target.starts_with(root) {
        return Err(secret_error(variable, std::io::ErrorKind::PermissionDenied));
    }
    if cfg!(not(target_arch = "wasm32")) {
        let canonical =
            |path: &Path| fsio::canonicalize(path).map_err(|kind| secret_error(variable, kind));
        let canonical_root = canonical(root)?;
        let parent = target.parent().unwrap_or(&target);
        if !canonical(parent)?.starts_with(&canonical_root) {
            return Err(secret_error(variable, std::io::ErrorKind::PermissionDenied));
        }
    }
    Ok(target)
}

/// Whether a key can be written as a `.env` line and read back unchanged:
/// non-empty, not starting with `#`, with no `=`, whitespace or control
/// character.
fn is_writable_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('#')
        && !key
            .chars()
            .any(|c| c == '=' || c.is_whitespace() || c.is_control())
}

/// Renders the file text: lines joined with `\n`, no trailing newline.
///
/// Nothing is rewritten: a key or a value the format cannot hold is an error.
fn render(entries: &[SaveEntry], mode: SaveMode) -> Result<String, ProviderError> {
    // Every line is non-empty, so a separator goes before each line but the first.
    fn start_line(out: &mut String) {
        if !out.is_empty() {
            out.push('\n');
        }
    }
    let mut out = String::new();
    for entry in entries {
        let key = entry.key.as_str();
        if !is_writable_key(key) {
            return Err(ProviderError::InvalidKey {
                key: entry.key.clone(),
            });
        }
        if let Some(description) = &entry.description {
            start_line(&mut out);
            out.push_str("# ");
            for c in description.chars() {
                match c {
                    '\r' | '\n' => out.push(' '),
                    '#' => out.push_str("(hash)"),
                    other => out.push(other),
                }
            }
        }
        start_line(&mut out);
        out.push_str(key);
        out.push('=');
        if mode == SaveMode::Template && entry.is_secret {
            continue;
        }
        let raw = match &entry.value {
            None => Cow::Borrowed(""),
            Some(ConfigValue::String(text)) => Cow::Borrowed(text.as_str()),
            Some(value) => Cow::Owned(serialize_value(value)),
        };
        if raw.contains(['\r', '\n']) {
            return Err(ProviderError::InvalidValue {
                key: entry.key.clone(),
            });
        }
        if !raw.is_empty() {
            push_quoted(&mut out, &raw);
        }
    }
    Ok(out)
}

/// Decodes `.env` file bytes, failing on invalid UTF-8.
///
/// The error is [`ProviderError::Parse`] at the one-based line and column
/// (counted in characters) of the first invalid byte; it never carries text.
fn decode_utf8(bytes: Vec<u8>) -> Result<String, ProviderError> {
    String::from_utf8(bytes).map_err(|err| {
        let valid = err.as_bytes().get(..err.utf8_error().valid_up_to());
        // The prefix is valid UTF-8 by construction, so this never falls back.
        let prefix = valid
            .and_then(|v| std::str::from_utf8(v).ok())
            .unwrap_or("");
        let line = prefix.matches('\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count())
            + 1;
        ProviderError::Parse { line, column }
    })
}

/// Trims every value and drops the variables that are empty afterwards.
fn trim_variables(raw: &mut BTreeMap<String, String>) {
    raw.retain(|_, value| {
        let trimmed = value.trim();
        if trimmed.len() != value.len() {
            *value = trimmed.to_owned();
        }
        !value.is_empty()
    });
}

impl EnvProvider {
    /// Whether a name passes the [`with_prefix`](Self::with_prefix) and
    /// [`with_allowed_keys`](Self::with_allowed_keys) filter (always, when
    /// neither is set).
    fn admits_name(&self, name: &str) -> bool {
        (self.prefixes.is_empty() && self.allowed_keys.is_empty())
            || self
                .prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix.as_str()))
            || self.allowed_keys.iter().any(|key| key == name)
    }

    /// Whether a variable is loaded: its name passes the filter, or it is the
    /// `NAME<suffix>` pointer of a named secret key whose `NAME` passes.
    fn admits(&self, variable: &str) -> bool {
        self.admits_name(variable)
            || self.secret_suffix.as_ref().is_some_and(|suffix| {
                variable.strip_suffix(suffix.as_str()).is_some_and(|name| {
                    self.secret_keys.iter().any(|key| key == name) && self.admits_name(name)
                })
            })
    }

    /// Resolves the `NAME<suffix>` pointers of the named secret keys.
    ///
    /// Removes each resolved key's pointer (and, for an empty secret, the
    /// plain key) from `raw` and returns the non-empty secret texts, which the
    /// caller loads untyped. Does nothing unless a suffix and keys are set.
    fn resolve_secret_files(
        &self,
        raw: &mut BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, ProviderError> {
        let mut secrets = BTreeMap::new();
        let Some(suffix) = &self.secret_suffix else {
            return Ok(secrets);
        };
        for key in &self.secret_keys {
            let variable = format!("{key}{suffix}");
            let Some(pointer) = raw.remove(&variable) else {
                continue;
            };
            if pointer.is_empty() {
                continue;
            }
            let path = match &self.secret_dir {
                Some(root) => contained_secret_path(&variable, root, Path::new(&pointer))?,
                None => PathBuf::from(pointer),
            };
            let bytes = fsio::read_capped(&path, DEFAULT_MAX_READ_BYTES)
                .map_err(|err| secret_file_error(&variable, &err))?
                .ok_or_else(|| secret_error(&variable, std::io::ErrorKind::NotFound))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| secret_error(&variable, std::io::ErrorKind::InvalidData))?;
            raw.remove(key);
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                secrets.insert(key.clone(), trimmed.to_owned());
            }
        }
        Ok(secrets)
    }

    /// Merges the parsed `.env` variables into `raw` by the precedence,
    /// first dropping the secret pointers of named keys unless file pointers
    /// are allowed.
    fn merge_file(&self, raw: &mut BTreeMap<String, String>, mut file: BTreeMap<String, String>) {
        file.retain(|key, _| self.admits(key));
        if !self.secret_pointers_from_file
            && let Some(suffix) = &self.secret_suffix
        {
            for key in &self.secret_keys {
                file.remove(&format!("{key}{suffix}"));
            }
        }
        match self.precedence {
            EnvPrecedence::FileWins => raw.extend(file),
            EnvPrecedence::EnvironmentWins => {
                for (key, value) in file {
                    raw.entry(key).or_insert(value);
                }
            }
        }
    }
}

impl ConfigProvider for EnvProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
        Ok(self
            .load_with_text()?
            .into_iter()
            .map(|(key, loaded)| (key, loaded.value))
            .collect())
    }

    /// Loads like `load` and keeps the original text of every value that
    /// best-effort typing changed (`123456` as `Int`, `007` as `Int(7)`,
    /// `true`, `null`, `1.50`), so a `String` key can still receive it.
    fn load_with_text(&self) -> Result<BTreeMap<String, LoadedValue>, ProviderError> {
        let mut raw: BTreeMap<String, String> = match &self.source {
            EnvSource::Process => std::env::vars_os()
                .filter_map(|(key, value)| {
                    let key = key.into_string().ok()?;
                    if !self.admits(&key) {
                        return None;
                    }
                    Some((key, value.into_string().ok()?))
                })
                .collect(),
            EnvSource::Fixed(vars) => vars
                .iter()
                .filter(|(key, _)| self.admits(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            EnvSource::None => BTreeMap::new(),
        };
        if !self.environment_only {
            let file = fsio::read_capped(&self.path, DEFAULT_MAX_READ_BYTES);
            let injected = matches!(self.source, EnvSource::Fixed(_));
            if let Some(bytes) = file_unless_unsupported(file, injected)? {
                self.merge_file(&mut raw, parse_dotenv(&decode_utf8(bytes)?));
            }
        }
        if self.trim_values {
            trim_variables(&mut raw);
        }
        let secrets = self.resolve_secret_files(&mut raw)?;
        let mut loaded: BTreeMap<String, LoadedValue> = raw
            .into_iter()
            .map(|(key, value)| {
                if self.raw_strings {
                    return (key, LoadedValue::new(ConfigValue::String(value)));
                }
                let typed = parse_env_value(&value);
                let loaded = match &typed {
                    ConfigValue::String(text) if *text == value => LoadedValue::new(typed),
                    _ => LoadedValue::with_text(typed, value),
                };
                (key, loaded)
            })
            .collect();
        loaded.extend(
            secrets
                .into_iter()
                .map(|(key, value)| (key, LoadedValue::new(ConfigValue::String(value)))),
        );
        Ok(loaded)
    }

    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError> {
        self.save_with(entries, mode, None, None)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::fs;

    use super::*;
    use crate::fsio::TempDir;

    fn temp_dir() -> TempDir {
        TempDir::new("pawells-config-env")
    }

    fn fixed(pairs: &[(&str, &str)]) -> EnvSource {
        EnvSource::Fixed(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    fn entry(
        key: &str,
        value: Option<ConfigValue>,
        secret: bool,
        description: Option<&str>,
    ) -> SaveEntry {
        SaveEntry::new(key, "", key, value, secret, description.map(str::to_owned))
    }

    fn text(value: &str) -> Option<ConfigValue> {
        Some(ConfigValue::String(value.to_owned()))
    }

    fn provider(dir: &TempDir, name: &str) -> EnvProvider {
        EnvProvider::new("env")
            .with_path(dir.join(name))
            .unwrap()
            .with_source(EnvSource::None)
            .with_precedence(EnvPrecedence::FileWins)
    }

    #[test]
    fn name_is_preserved() {
        let dir = temp_dir();
        assert_eq!(provider(&dir, ".env").name(), "env");
    }

    #[test]
    fn loads_fixed_values_typed() {
        let dir = temp_dir();
        let p = provider(&dir, "absent.env").with_source(fixed(&[
            ("A_BOOL", "true"),
            ("A_NUM", "42"),
            ("A_LIST", "[\"a\",\"b\"]"),
            ("A_TEXT", "hello world"),
        ]));
        let loaded = p.load().unwrap();
        assert_eq!(loaded.get("A_BOOL"), Some(&ConfigValue::Bool(true)));
        assert_eq!(loaded.get("A_NUM"), Some(&ConfigValue::Int(42)));
        assert_eq!(
            loaded.get("A_LIST"),
            Some(&ConfigValue::StringList(vec![
                "a".to_owned(),
                "b".to_owned()
            ]))
        );
        assert_eq!(loaded.get("A_TEXT"), text("hello world").as_ref());
    }

    #[test]
    fn unsupported_file_access_is_no_file_only_for_injected_variables() {
        let unsupported = || {
            Err(ProviderError::Io {
                path: PathBuf::from(".env"),
                kind: std::io::ErrorKind::Unsupported,
            })
        };
        assert_eq!(file_unless_unsupported(unsupported(), true), Ok(None));
        assert_eq!(file_unless_unsupported(unsupported(), false), unsupported());
        let denied = || {
            Err(ProviderError::Io {
                path: PathBuf::from(".env"),
                kind: std::io::ErrorKind::PermissionDenied,
            })
        };
        assert_eq!(file_unless_unsupported(denied(), true), denied());
        assert_eq!(
            file_unless_unsupported(Ok(Some(vec![1])), true),
            Ok(Some(vec![1]))
        );
    }

    #[test]
    fn secret_file_errors_drop_the_pointer_path() {
        let pointer = PathBuf::from("hunter2-sentinel");
        for (inner, kind) in [
            (
                ProviderError::Io {
                    path: pointer.clone(),
                    kind: std::io::ErrorKind::Unsupported,
                },
                std::io::ErrorKind::Unsupported,
            ),
            (
                ProviderError::PathTraversal {
                    path: pointer.clone(),
                },
                std::io::ErrorKind::InvalidInput,
            ),
            (
                ProviderError::FileTooLarge {
                    path: pointer.clone(),
                    limit: 1,
                },
                std::io::ErrorKind::InvalidData,
            ),
        ] {
            let err = secret_file_error("DB_PASSWORD_FILE", &inner);
            assert_eq!(
                err,
                ProviderError::SecretFile {
                    variable: "DB_PASSWORD_FILE".to_owned(),
                    kind,
                }
            );
            assert!(!format!("{err}{err:?}").contains("hunter2-sentinel"));
        }
    }

    #[test]
    fn process_source_loads_without_error() {
        let dir = temp_dir();
        let p = EnvProvider::new("env")
            .with_path(dir.join("absent.env"))
            .unwrap();
        assert!(p.load().is_ok());
    }

    #[test]
    fn environment_wins_over_the_file_by_default() {
        let dir = temp_dir();
        fs::write(dir.join(".env"), "HOST=localhost\nONLY_FILE=x\n").unwrap();
        let p = EnvProvider::new("env")
            .with_path(dir.join(".env"))
            .unwrap()
            .with_source(fixed(&[("HOST", "prod.example.com")]));
        let loaded = p.load().unwrap();
        assert_eq!(loaded.get("HOST"), text("prod.example.com").as_ref());
        assert_eq!(loaded.get("ONLY_FILE"), text("x").as_ref());
    }

    #[test]
    fn file_wins_overrides_environment() {
        let dir = temp_dir();
        fs::write(
            dir.join(".env"),
            "# c\nHOST=localhost\nPORT=\"8080\"\nSECRET='x'\n",
        )
        .unwrap();
        let p = provider(&dir, ".env")
            .with_source(fixed(&[("HOST", "prod.example.com"), ("OTHER", "kept")]));
        let loaded = p.load().unwrap();
        assert_eq!(loaded.get("HOST"), text("localhost").as_ref());
        assert_eq!(loaded.get("PORT"), Some(&ConfigValue::Int(8080)));
        assert_eq!(loaded.get("SECRET"), text("x").as_ref());
        assert_eq!(loaded.get("OTHER"), text("kept").as_ref());
    }

    #[test]
    fn environment_only_skips_the_file_and_keeps_the_save_path() {
        let dir = temp_dir();
        fs::write(dir.join(".env"), "A=file\nB=file\n").unwrap();
        let p = provider(&dir, ".env")
            .with_source(fixed(&[("A", "env")]))
            .environment_only();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("A"), text("env").as_ref());
        p.save(&[entry("S", text("1"), false, None)], SaveMode::Snapshot)
            .unwrap();
        assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "S=\"1\"");
    }

    #[test]
    fn raw_strings_keep_every_value_as_text() {
        let dir = temp_dir();
        let p = provider(&dir, "absent.env")
            .with_source(fixed(&[("A", "007"), ("B", "true"), ("C", "[\"x\"]")]))
            .raw_strings();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.get("A"), text("007").as_ref());
        assert_eq!(loaded.get("B"), text("true").as_ref());
        assert_eq!(loaded.get("C"), text("[\"x\"]").as_ref());
    }

    #[test]
    fn trim_values_trims_and_drops_empty() {
        let dir = temp_dir();
        let p = provider(&dir, "absent.env")
            .with_source(fixed(&[("A", "  x y \n"), ("B", " \t"), ("C", "")]))
            .trim_values();
        let loaded = p.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("A"), text("x y").as_ref());
        let untrimmed = provider(&dir, "absent.env")
            .with_source(fixed(&[("C", "")]))
            .load()
            .unwrap();
        assert_eq!(untrimmed.get("C"), text("").as_ref());
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = temp_dir();
        assert!(provider(&dir, "absent.env").load().unwrap().is_empty());
    }

    #[test]
    fn parent_dir_is_rejected_by_with_path() {
        assert!(matches!(
            EnvProvider::new("env").with_path("a/../b.env"),
            Err(ProviderError::PathTraversal { .. })
        ));
        assert!(matches!(
            EnvProvider::new("env").with_path(""),
            Err(ProviderError::PathTraversal { .. })
        ));
    }

    #[test]
    fn save_with_rejects_parent_dir_override() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        assert!(matches!(
            p.save_with(&[], SaveMode::Template, Some(Path::new("x/../y")), None),
            Err(ProviderError::PathTraversal { .. })
        ));
    }

    #[test]
    fn writes_quoted_values() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        p.save(
            &[
                entry("NAME", text("my app"), false, None),
                entry("PORT", Some(ConfigValue::Int(8080)), false, None),
            ],
            SaveMode::Snapshot,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "NAME=\"my app\"\nPORT=\"8080\""
        );
    }

    #[test]
    fn empty_entries_write_empty_file() {
        let dir = temp_dir();
        provider(&dir, ".env")
            .save(&[], SaveMode::Template)
            .unwrap();
        assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "");
    }

    #[test]
    fn template_blanks_secrets_and_snapshot_keeps_them() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        let entries = [
            entry("TOKEN", text("hunter2"), true, None),
            entry("HOST", text("localhost"), false, None),
        ];
        p.save(&entries, SaveMode::Template).unwrap();
        let template = fs::read_to_string(dir.join(".env")).unwrap();
        assert_eq!(template, "TOKEN=\nHOST=\"localhost\"");
        assert!(!template.contains("hunter2"));

        p.save(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "TOKEN=\"hunter2\"\nHOST=\"localhost\""
        );
    }

    #[test]
    fn template_secret_without_value_keeps_its_blank_line() {
        // The manager passes a template secret with `value: None`.
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        p.save(
            &[
                entry("TOKEN", None, true, Some("API token")),
                entry("HOST", text("localhost"), false, None),
            ],
            SaveMode::Template,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "# API token\nTOKEN=\nHOST=\"localhost\""
        );
    }

    #[test]
    fn none_and_null_values_are_blank() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        p.save(
            &[
                entry("A", None, false, None),
                entry("B", Some(ConfigValue::Null), false, None),
                entry("C", text(""), false, None),
            ],
            SaveMode::Snapshot,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "A=\nB=\nC=");
    }

    #[test]
    fn list_values_are_json_and_quote_escaped() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        let list = ConfigValue::StringList(vec!["a b".to_owned(), "c #d".to_owned()]);
        p.save(
            &[entry("L", Some(list.clone()), false, None)],
            SaveMode::Snapshot,
        )
        .unwrap();
        let file = fs::read_to_string(dir.join(".env")).unwrap();
        assert_eq!(file, "L=\"[\\\"a b\\\",\\\"c #d\\\"]\"");
        assert_eq!(p.load().unwrap().get("L"), Some(&list));
    }

    #[test]
    fn description_is_a_sanitized_comment() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        p.save(
            &[entry("A", text("1"), false, Some("line one\r\nline # two"))],
            SaveMode::Snapshot,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".env")).unwrap(),
            "# line one  line (hash) two\nA=\"1\""
        );
        assert_eq!(p.load().unwrap().len(), 1);
    }

    #[test]
    fn values_with_line_breaks_are_rejected_before_writing() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        for bad in ["a\nb", "a\r\nb", "trailing\r", "\n"] {
            let result = p.save(
                &[
                    entry("GOOD", text("1"), false, None),
                    entry("BAD", text(bad), false, None),
                ],
                SaveMode::Snapshot,
            );
            assert_eq!(
                result,
                Err(ProviderError::InvalidValue {
                    key: "BAD".to_owned()
                })
            );
            assert!(!format!("{result:?}").contains(bad));
            assert!(!dir.join(".env").exists());
        }
        // A template never renders a secret value, so it cannot fail on one.
        p.save(&[entry("S", text("a\nb"), true, None)], SaveMode::Template)
            .unwrap();
        assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "S=");
    }

    #[test]
    fn invalid_keys_are_rejected_before_writing() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        for bad in [
            "BAD=KEY", "A\n=B", "", "\r\n", "A\nB", "A B", " A", "A\t", "#A", "A\u{0}B", "A\u{a0}B",
        ] {
            let result = p.save(
                &[
                    entry("GOOD", text("1"), false, None),
                    entry(bad, text("2"), false, None),
                ],
                SaveMode::Snapshot,
            );
            assert_eq!(
                result,
                Err(ProviderError::InvalidKey {
                    key: bad.to_owned()
                }),
                "{bad:?}"
            );
            assert!(!dir.join(".env").exists());
        }
    }

    #[test]
    fn writable_keys_and_values_round_trip_unchanged() {
        let dir = temp_dir();
        let p = provider(&dir, ".env").raw_strings();
        let pairs = [
            ("A", "plain"),
            ("a.b-c/d:e", "x # y"),
            ("K#1", "tab\tinside"),
            ("Ü_ß", " edge spaces "),
            ("Q", "say \"hi\" \\ back"),
        ];
        let entries: Vec<SaveEntry> = pairs
            .iter()
            .map(|(k, v)| entry(k, text(v), false, None))
            .collect();
        p.save(&entries, SaveMode::Snapshot).unwrap();
        let loaded = p.load().unwrap();
        for (key, value) in pairs {
            assert_eq!(loaded.get(key), text(value).as_ref(), "{key}");
        }
        assert_eq!(loaded.len(), pairs.len());
    }

    #[test]
    fn invalid_utf8_file_is_a_positioned_parse_error() {
        let dir = temp_dir();
        fs::write(dir.join(".env"), b"A=1\nSECRET=ab\xffcd\n").unwrap();
        let err = provider(&dir, ".env").load().unwrap_err();
        assert_eq!(
            err,
            ProviderError::Parse {
                line: 2,
                column: 10
            }
        );
        assert!(!format!("{err:?}{err}").contains("ab"));
        fs::write(dir.join(".env"), b"\xc3").unwrap();
        assert_eq!(
            provider(&dir, ".env").load(),
            Err(ProviderError::Parse { line: 1, column: 1 })
        );
    }

    #[test]
    fn file_mode_above_0o7777_is_rejected() {
        assert!(matches!(
            EnvProvider::new("env").with_file_mode(0o10_000),
            Err(ProviderError::InvalidFileMode { mode: 0o10_000 })
        ));
        assert!(EnvProvider::new("env").with_file_mode(0o7777).is_ok());
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        assert_eq!(
            p.save_with(
                &[entry("A", text("1"), false, None)],
                SaveMode::Snapshot,
                None,
                Some(0o20_000)
            ),
            Err(ProviderError::InvalidFileMode { mode: 0o20_000 })
        );
        assert!(!dir.join(".env").exists());
    }

    #[cfg(unix)]
    #[test]
    fn custom_file_mode_and_save_with_override() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        let p = provider(&dir, ".env").with_file_mode(0o640).unwrap();
        let entries = [entry("A", text("1"), false, None)];
        p.save(&entries, SaveMode::Snapshot).unwrap();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir.join(".env")), 0o640);
        let other = dir.join("other.env");
        p.save_with(&entries, SaveMode::Snapshot, Some(&other), Some(0o604))
            .unwrap();
        assert_eq!(mode(other), 0o604);
    }

    #[test]
    fn save_with_overrides_path_and_leaves_default_untouched() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        let other = dir.join(".env.example");
        p.save_with(
            &[entry("A", text("1"), false, None)],
            SaveMode::Snapshot,
            Some(&other),
            None,
        )
        .unwrap();
        assert!(!dir.join(".env").exists());
        assert_eq!(fs::read_to_string(other).unwrap(), "A=\"1\"");
    }

    #[test]
    fn round_trips_awkward_values() {
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        let awkward = [
            "value #not-a-comment",
            "  padded  ",
            "say \"hi\"",
            "dir\\sub",
            "trailing\\",
            "\"",
            "'",
            "a=b",
            "",
            "ünï ✓ #x",
            "[1, 2] # tail",
        ];
        for (index, value) in awkward.iter().enumerate() {
            let key = format!("K{index}");
            p.save(&[entry(&key, text(value), false, None)], SaveMode::Snapshot)
                .unwrap();
            let file = fs::read_to_string(dir.join(".env")).unwrap();
            let parsed = parse_dotenv(&file);
            assert_eq!(
                parsed.get(&key).map(String::as_str),
                Some(*value),
                "{value:?}"
            );
        }
        // Non-numeric-looking values also survive the typed load unchanged.
        p.save(
            &[entry("T", text("  padded # x  "), false, None)],
            SaveMode::Snapshot,
        )
        .unwrap();
        assert_eq!(p.load().unwrap().get("T"), text("  padded # x  ").as_ref());
    }

    #[test]
    fn oversized_file_is_rejected() {
        let dir = temp_dir();
        let size = usize::try_from(DEFAULT_MAX_READ_BYTES).unwrap() + 1;
        fs::write(dir.join(".env"), vec![b'x'; size]).unwrap();
        assert!(matches!(
            provider(&dir, ".env").load(),
            Err(ProviderError::FileTooLarge { .. })
        ));
    }

    #[test]
    fn debug_hides_fixed_values() {
        let source = fixed(&[("TOKEN", "s3cr3t-sentinel-value")]);
        let shown = format!("{source:?}");
        assert!(shown.contains("TOKEN"));
        assert!(!shown.contains("s3cr3t-sentinel-value"));
    }

    #[cfg(unix)]
    #[test]
    fn new_file_has_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        let p = provider(&dir, ".env");
        p.save(&[entry("A", text("1"), false, None)], SaveMode::Snapshot)
            .unwrap();
        let mode = fs::metadata(dir.join(".env")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_rejected_on_load_and_save() {
        let dir = temp_dir();
        let target = dir.join("target.env");
        fs::write(&target, "T=1").unwrap();
        let link = dir.join("link.env");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let p = EnvProvider::new("env")
            .with_path(&link)
            .unwrap()
            .with_source(EnvSource::None);
        assert!(matches!(
            p.load(),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        assert!(matches!(
            p.save(&[entry("A", text("1"), false, None)], SaveMode::Snapshot),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        assert_eq!(fs::read_to_string(&target).unwrap(), "T=1");
    }
}

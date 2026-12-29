//! The JSON file configuration provider.
//!
//! [`JsonProvider`] reads and writes one JSON file. On load, one level of
//! nesting is flattened into `SECTION_FIELD` keys, so
//! `{"DATABASE": {"HOST": "x"}}` yields `DATABASE_HOST`. On save, entries are
//! grouped back into sections.
//!
//! The file rules (no `..`, no symlink final component, 10 MiB read cap, atomic
//! write with mode `0o600`) come from the shared file-safety helpers. Errors
//! never carry file content: a syntax error reports only its line and column.
//!
//! # Example
//!
//! ```
//! use pawells_config::json::JsonProvider;
//! use pawells_config::provider::ConfigProvider;
//!
//! // A fresh directory of its own, so no file left on disk can change the result.
//! let dir = std::env::temp_dir().join(format!("pawells-config-doc-json-{}", std::process::id()));
//! std::fs::create_dir(&dir).map_err(|err| pawells_config::error::ProviderError::Io {
//!     path: dir.clone(),
//!     kind: err.kind(),
//! })?;
//! let provider = JsonProvider::new("json").with_path(dir.join("config.json"))?;
//! assert_eq!(provider.name(), "json");
//! // A missing optional file loads as empty.
//! assert!(provider.load()?.is_empty());
//! # let _ = std::fs::remove_dir(&dir);
//! # Ok::<(), pawells_config::error::ProviderError>(())
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::ProviderError;
use crate::fsio::{self, DEFAULT_FILE_MODE, DEFAULT_MAX_READ_BYTES};
use crate::literal::json_to_config_value;
use crate::provider::{ConfigProvider, SaveEntry, SaveMode};
use crate::value::ConfigValue;

/// A configuration provider backed by a JSON file.
///
/// Loading skips a leading UTF-8 byte order mark and flattens one level of
/// nesting into `SECTION_FIELD` keys; a top-level non-object value keeps its
/// own key; objects at the third level are dropped; arrays become lists when
/// they are homogeneous scalars and are skipped otherwise. Dropped and skipped
/// entries are not reported. A root that is not an object is
/// [`ProviderError::Parse`]. A missing file loads as empty unless
/// [`with_required`](Self::with_required) is set.
///
/// Saving groups entries by section in first-appearance order and writes
/// tab-indented JSON atomically with mode `0o600` (unix) unless overridden.
///
/// # Example
///
/// ```
/// use pawells_config::json::JsonProvider;
///
/// let provider = JsonProvider::new("json")
///     .with_path("settings/config.json")?
///     .with_required(true)
///     .with_file_mode(0o640)?;
/// assert!(JsonProvider::new("json").with_file_mode(0o10_000).is_err());
/// assert!(JsonProvider::new("json").with_path("../escape.json").is_err());
/// # let _ = provider;
/// # Ok::<(), pawells_config::error::ProviderError>(())
/// ```
#[derive(Clone, Debug)]
pub struct JsonProvider {
    name: String,
    path: PathBuf,
    required: bool,
    file_mode: Option<u32>,
}

impl JsonProvider {
    /// Creates a provider reading `<cwd>/config.json`, not required.
    ///
    /// When the working directory cannot be determined (for example on
    /// `wasm32`), the path is the relative `config.json`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        let path = std::env::current_dir()
            .map(|dir| dir.join("config.json"))
            .unwrap_or_else(|_| PathBuf::from("config.json"));
        Self {
            name: name.into(),
            path,
            required: false,
            file_mode: None,
        }
    }

    /// Sets the file path.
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

    /// Sets whether a missing file is an error ([`ProviderError::NotFound`]).
    #[must_use]
    pub fn with_required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Sets the unix permission bits for written files (default `0o600`).
    /// Ignored on other targets: on Windows a written file inherits the ACLs
    /// of its directory.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::InvalidFileMode`] when `mode` has bits above
    /// `0o7777`.
    pub fn with_file_mode(mut self, mode: u32) -> Result<Self, ProviderError> {
        self.file_mode = Some(fsio::check_mode(mode)?);
        Ok(self)
    }

    /// The configured file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Saves like [`ConfigProvider::save`], overriding the output path and/or
    /// file mode for this call only.
    ///
    /// `None` keeps the provider's own path or mode.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::PathTraversal`] or
    /// [`ProviderError::SymlinkRejected`] for an unsafe path,
    /// [`ProviderError::KeyCollision`] when a flat key equals a section name,
    /// [`ProviderError::InvalidFileMode`] for an override mode above
    /// `0o7777`, and [`ProviderError::Io`] when the write fails.
    pub fn save_with(
        &self,
        entries: &[SaveEntry],
        mode: SaveMode,
        path: Option<&Path>,
        file_mode: Option<u32>,
    ) -> Result<(), ProviderError> {
        let bits = fsio::check_mode(file_mode.or(self.file_mode).unwrap_or(DEFAULT_FILE_MODE))?;
        let text = render(entries, mode)?;
        let target = path.unwrap_or(&self.path);
        fsio::write_atomic(target, text.as_bytes(), bits)
    }
}

impl ConfigProvider for JsonProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
        let Some(bytes) = fsio::read_capped(&self.path, DEFAULT_MAX_READ_BYTES)? else {
            return if self.required {
                Err(ProviderError::NotFound {
                    path: self.path.clone(),
                })
            } else {
                Ok(BTreeMap::new())
            };
        };
        let text = bytes.strip_prefix(UTF8_BOM).unwrap_or(&bytes);
        let root: Value = serde_json::from_slice(text).map_err(|err| ProviderError::Parse {
            line: err.line(),
            column: err.column(),
        })?;
        match root {
            Value::Object(top) => flatten_object(top),
            _ => Err(root_position(text)),
        }
    }

    fn save(&self, entries: &[SaveEntry], mode: SaveMode) -> Result<(), ProviderError> {
        self.save_with(entries, mode, None, None)
    }
}

fn insert_unique(
    out: &mut BTreeMap<String, ConfigValue>,
    key: String,
    value: ConfigValue,
) -> Result<(), ProviderError> {
    use std::collections::btree_map::Entry;
    match out.entry(key) {
        Entry::Occupied(slot) => Err(ProviderError::KeyCollision {
            key: slot.key().clone(),
        }),
        Entry::Vacant(slot) => {
            slot.insert(value);
            Ok(())
        }
    }
}

/// The UTF-8 byte order mark, skipped before parsing.
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The parse error for a root that is not an object: the one-based line and
/// column (in bytes) of the first non-whitespace byte, where the root starts.
fn root_position(text: &[u8]) -> ProviderError {
    let start = text
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(text.len());
    let before = text.get(..start).unwrap_or(text);
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    let column = before.iter().rev().take_while(|b| **b != b'\n').count() + 1;
    ProviderError::Parse { line, column }
}

/// Flattens one level of nesting of the root object, moving the strings out
/// of the parsed tree instead of cloning them.
fn flatten_object(
    top: serde_json::Map<String, Value>,
) -> Result<BTreeMap<String, ConfigValue>, ProviderError> {
    let mut out = BTreeMap::new();
    for (name, value) in top {
        if let Value::Object(section) = value {
            for (field, inner) in section {
                // Third-level objects are dropped.
                if inner.is_object() {
                    continue;
                }
                if let Some(converted) = json_to_config_value(inner) {
                    insert_unique(&mut out, format!("{name}_{field}"), converted)?;
                }
            }
        } else if let Some(converted) = json_to_config_value(value) {
            insert_unique(&mut out, name, converted)?;
        }
    }
    Ok(out)
}

/// A leaf of the output document, borrowed from its entry; `None` is `null`
/// (a secret in `SaveMode::Template`).
type Leaf<'a> = Option<&'a ConfigValue>;

/// A top-level slot of the output document, tracked by provenance.
enum Slot<'a> {
    Flat(Leaf<'a>),
    /// The fields in insertion order, with an index from field name to
    /// position so a repeated field is replaced in place.
    Section(Vec<(&'a str, Leaf<'a>)>, BTreeMap<&'a str, usize>),
}

fn collision(key: &str) -> ProviderError {
    ProviderError::KeyCollision {
        key: key.to_owned(),
    }
}

/// Groups entries and renders the document text (tabs, no trailing newline).
fn render(entries: &[SaveEntry], mode: SaveMode) -> Result<String, ProviderError> {
    let mut slots: Vec<(&str, Slot<'_>)> = Vec::new();
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();

    for entry in entries {
        // A template keeps a secret key visible as `null`, whether or not a
        // value was passed; any other entry without a value is omitted.
        let leaf = if mode == SaveMode::Template && entry.is_secret {
            None
        } else if let Some(value) = &entry.value {
            Some(value)
        } else {
            continue;
        };

        if entry.section.is_empty() {
            match index.get(entry.field.as_str()).copied() {
                Some(at) => match slots.get_mut(at) {
                    Some((_, Slot::Flat(existing))) => *existing = leaf,
                    _ => return Err(collision(&entry.field)),
                },
                None => {
                    index.insert(&entry.field, slots.len());
                    slots.push((&entry.field, Slot::Flat(leaf)));
                }
            }
        } else {
            let at = match index.get(entry.section.as_str()).copied() {
                Some(at) => at,
                None => {
                    let at = slots.len();
                    index.insert(&entry.section, at);
                    slots.push((&entry.section, Slot::Section(Vec::new(), BTreeMap::new())));
                    at
                }
            };
            match slots.get_mut(at) {
                Some((_, Slot::Section(fields, positions))) => {
                    match positions.get(entry.field.as_str()).copied() {
                        Some(position) => {
                            if let Some((_, existing)) = fields.get_mut(position) {
                                *existing = leaf;
                            }
                        }
                        None => {
                            positions.insert(&entry.field, fields.len());
                            fields.push((&entry.field, leaf));
                        }
                    }
                }
                _ => return Err(collision(&entry.section)),
            }
        }
    }

    let mut out = String::new();
    if slots.is_empty() {
        out.push_str("{}");
        return Ok(out);
    }
    out.push_str("{\n");
    for (position, (name, slot)) in slots.iter().enumerate() {
        if position > 0 {
            out.push_str(",\n");
        }
        indent(&mut out, 1);
        push_string(&mut out, name)?;
        out.push_str(": ");
        match slot {
            Slot::Flat(value) => write_leaf(&mut out, *value, 1)?,
            Slot::Section(fields, _) => {
                out.push_str("{\n");
                for (field_position, (field, value)) in fields.iter().enumerate() {
                    if field_position > 0 {
                        out.push_str(",\n");
                    }
                    indent(&mut out, 2);
                    push_string(&mut out, field)?;
                    out.push_str(": ");
                    write_leaf(&mut out, *value, 2)?;
                }
                out.push('\n');
                indent(&mut out, 1);
                out.push('}');
            }
        }
    }
    out.push_str("\n}");
    Ok(out)
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push('\t');
    }
}

fn push_string(out: &mut String, text: &str) -> Result<(), ProviderError> {
    let escaped = serde_json::to_string(text).map_err(|_| ProviderError::Serialization)?;
    out.push_str(&escaped);
    Ok(())
}

/// Writes a leaf value; non-empty lists are expanded one element per line.
///
/// `Null` and a `None` leaf are `null` and lists are arrays. Floats are
/// finite by contract (`ConfigValue::check_finite`); a non-finite float, which
/// cannot occur, is written as `null` rather than panicking.
fn write_leaf(out: &mut String, leaf: Leaf<'_>, depth: usize) -> Result<(), ProviderError> {
    match leaf {
        None | Some(ConfigValue::Null) => out.push_str("null"),
        Some(ConfigValue::String(text)) => push_string(out, text)?,
        Some(ConfigValue::Int(i)) => out.push_str(&i.to_string()),
        Some(ConfigValue::UInt(u)) => out.push_str(&u.to_string()),
        Some(ConfigValue::Float(f)) => push_float(out, *f)?,
        Some(ConfigValue::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        Some(ConfigValue::StringList(items)) => {
            write_items(out, items, depth, |out, item| push_string(out, item))?;
        }
        Some(ConfigValue::IntList(items)) => write_items(out, items, depth, |out, item| {
            out.push_str(&item.to_string());
            Ok(())
        })?,
        Some(ConfigValue::FloatList(items)) => {
            write_items(out, items, depth, |out, item| push_float(out, *item))?;
        }
        Some(ConfigValue::BoolList(items)) => write_items(out, items, depth, |out, item| {
            out.push_str(if *item { "true" } else { "false" });
            Ok(())
        })?,
    }
    Ok(())
}

/// Writes a float as JSON (`null` when it is not finite).
fn push_float(out: &mut String, value: f64) -> Result<(), ProviderError> {
    if value.is_finite() {
        let text = serde_json::to_string(&value).map_err(|_| ProviderError::Serialization)?;
        out.push_str(&text);
    } else {
        out.push_str("null");
    }
    Ok(())
}

/// Writes a list: `[]` when empty, else one element per line at `depth + 1`.
fn write_items<T>(
    out: &mut String,
    items: &[T],
    depth: usize,
    mut item: impl FnMut(&mut String, &T) -> Result<(), ProviderError>,
) -> Result<(), ProviderError> {
    if items.is_empty() {
        out.push_str("[]");
        return Ok(());
    }
    out.push_str("[\n");
    for (position, value) in items.iter().enumerate() {
        if position > 0 {
            out.push_str(",\n");
        }
        indent(out, depth + 1);
        item(out, value)?;
    }
    out.push('\n');
    indent(out, depth);
    out.push(']');
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::fs;

    use super::*;
    use crate::fsio::TempDir;

    fn temp_dir() -> TempDir {
        TempDir::new("pawells-config-json")
    }

    trait TempDirExt {
        fn provider(&self, content: &str) -> JsonProvider;
    }

    impl TempDirExt for TempDir {
        fn provider(&self, content: &str) -> JsonProvider {
            let path = self.join("config.json");
            fs::write(&path, content).unwrap();
            JsonProvider::new("json").with_path(path).unwrap()
        }
    }

    fn s(text: &str) -> ConfigValue {
        ConfigValue::String(text.to_owned())
    }

    fn entry(section: &str, field: &str, value: Option<ConfigValue>, secret: bool) -> SaveEntry {
        let key = if section.is_empty() {
            field.to_owned()
        } else {
            format!("{section}_{field}")
        };
        SaveEntry::new(key, section, field, value, secret, None)
    }

    #[test]
    fn flattens_one_level() {
        let dir = temp_dir();
        let values = dir
            .provider(r#"{"DATABASE":{"HOST":"x","PORT":5432,"DEBUG":false}}"#)
            .load()
            .unwrap();
        assert_eq!(values.get("DATABASE_HOST"), Some(&s("x")));
        assert_eq!(values.get("DATABASE_PORT"), Some(&ConfigValue::Int(5432)));
        assert_eq!(
            values.get("DATABASE_DEBUG"),
            Some(&ConfigValue::Bool(false))
        );
        assert_eq!(values.len(), 3);
    }

    #[test]
    fn keeps_top_level_scalars_and_lists() {
        let dir = temp_dir();
        let values = dir
            .provider(
                r#"{"VERSION":"1.0.0","MAX":3,"HOSTS":["a","b"],"NOTHING":null,"MIX":[1,"a"]}"#,
            )
            .load()
            .unwrap();
        assert_eq!(values.get("VERSION"), Some(&s("1.0.0")));
        assert_eq!(values.get("MAX"), Some(&ConfigValue::Int(3)));
        assert_eq!(
            values.get("HOSTS"),
            Some(&ConfigValue::StringList(vec!["a".into(), "b".into()]))
        );
        assert_eq!(values.get("NOTHING"), Some(&ConfigValue::Null));
        assert!(!values.contains_key("MIX"));
    }

    #[test]
    fn third_level_object_is_dropped() {
        let dir = temp_dir();
        let values = dir
            .provider(r#"{"APP":{"HOST":"h","DEEP":{"X":1}}}"#)
            .load()
            .unwrap();
        assert_eq!(values.get("APP_HOST"), Some(&s("h")));
        assert!(!values.contains_key("APP_DEEP"));
        assert!(!values.contains_key("APP_DEEP_X"));
    }

    #[test]
    fn non_object_root_is_a_parse_error() {
        let dir = temp_dir();
        for text in ["[1,2]", "\"x\"", "5", "null", "true"] {
            assert_eq!(
                dir.provider(text).load(),
                Err(ProviderError::Parse { line: 1, column: 1 }),
                "{text}"
            );
        }
        assert_eq!(
            dir.provider("\n\n  [\"s3cr3t\"]").load(),
            Err(ProviderError::Parse { line: 3, column: 3 })
        );
        assert_eq!(
            dir.provider("\u{feff}[1]").load(),
            Err(ProviderError::Parse { line: 1, column: 1 })
        );
    }

    #[test]
    fn byte_order_mark_is_skipped() {
        let dir = temp_dir();
        let values = dir.provider("\u{feff}{\"A\":1}").load().unwrap();
        assert_eq!(values.get("A"), Some(&ConfigValue::Int(1)));
        // Only one leading mark is skipped; a second one is invalid JSON.
        assert!(matches!(
            dir.provider("\u{feff}\u{feff}{}").load(),
            Err(ProviderError::Parse { .. })
        ));
    }

    #[test]
    fn file_mode_above_0o7777_is_rejected() {
        assert!(matches!(
            JsonProvider::new("json").with_file_mode(0o10_000),
            Err(ProviderError::InvalidFileMode { mode: 0o10_000 })
        ));
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [entry("", "K", Some(s("v")), false)];
        assert_eq!(
            provider.save_with(&entries, SaveMode::Snapshot, None, Some(0o40_000)),
            Err(ProviderError::InvalidFileMode { mode: 0o40_000 })
        );
        assert_eq!(fs::read_to_string(provider.path()).unwrap(), "{}");
    }

    #[test]
    fn missing_file_is_empty_unless_required() {
        let dir = temp_dir();
        let path = dir.join("absent.json");
        let optional = JsonProvider::new("json").with_path(path.clone()).unwrap();
        assert!(optional.load().unwrap().is_empty());
        let required = optional.with_required(true);
        assert_eq!(required.load(), Err(ProviderError::NotFound { path }));
    }

    #[test]
    fn invalid_json_reports_position_without_input() {
        let dir = temp_dir();
        let secret = "s3cr3t-sentinel-value";
        let err = dir
            .provider(&format!("{{\n  \"A\": \"{secret}\" oops\n}}"))
            .load()
            .unwrap_err();
        assert!(matches!(err, ProviderError::Parse { line: 2, .. }));
        assert!(!err.to_string().contains(secret));
        assert!(!format!("{err:?}").contains(secret));
    }

    #[test]
    fn flattened_key_colliding_with_literal_is_error_both_orders() {
        let dir = temp_dir();
        let expected = Err(ProviderError::KeyCollision {
            key: "APP_HOST".to_owned(),
        });
        assert_eq!(
            dir.provider(r#"{"APP_HOST":"flat","APP":{"HOST":"nested"}}"#)
                .load(),
            expected
        );
        assert_eq!(
            dir.provider(r#"{"APP":{"HOST":"nested"},"APP_HOST":"flat"}"#)
                .load(),
            expected
        );
    }

    #[test]
    fn constructor_rejects_parent_dir() {
        assert!(matches!(
            JsonProvider::new("json").with_path("a/../b.json"),
            Err(ProviderError::PathTraversal { .. })
        ));
    }

    #[test]
    fn defaults() {
        let provider = JsonProvider::new("json");
        assert!(provider.path().ends_with("config.json"));
        assert!(!provider.required);
        assert_eq!(provider.file_mode, None);
    }

    #[test]
    fn save_groups_by_section_with_tabs() {
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [
            entry("DB", "HOST", Some(s("dbhost")), false),
            entry("", "VERSION", Some(s("1.2.3")), false),
            entry("DB", "PORT", Some(ConfigValue::Int(5432)), false),
            entry("CACHE", "TTL", Some(ConfigValue::Float(1.5)), false),
            entry(
                "",
                "TAGS",
                Some(ConfigValue::StringList(vec!["a".into(), "b".into()])),
                false,
            ),
            entry("", "NONE", Some(ConfigValue::StringList(vec![])), false),
        ];
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        let text = fs::read_to_string(provider.path()).unwrap();
        let expected = "{\n\t\"DB\": {\n\t\t\"HOST\": \"dbhost\",\n\t\t\"PORT\": 5432\n\t},\n\t\"VERSION\": \"1.2.3\",\n\t\"CACHE\": {\n\t\t\"TTL\": 1.5\n\t},\n\t\"TAGS\": [\n\t\t\"a\",\n\t\t\"b\"\n\t],\n\t\"NONE\": []\n}";
        assert_eq!(text, expected);
    }

    #[test]
    fn empty_save_writes_empty_object() {
        let dir = temp_dir();
        let provider = dir.provider("{\"OLD\":1}");
        provider.save(&[], SaveMode::Snapshot).unwrap();
        assert_eq!(fs::read_to_string(provider.path()).unwrap(), "{}");
    }

    #[test]
    fn template_nulls_secrets_snapshot_keeps_them() {
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [
            entry("APP", "HOST", Some(s("h")), false),
            entry("APP", "SECRET", Some(s("real")), true),
        ];
        provider.save(&entries, SaveMode::Template).unwrap();
        assert_eq!(
            fs::read_to_string(provider.path()).unwrap(),
            "{\n\t\"APP\": {\n\t\t\"HOST\": \"h\",\n\t\t\"SECRET\": null\n\t}\n}"
        );
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            fs::read_to_string(provider.path()).unwrap(),
            "{\n\t\"APP\": {\n\t\t\"HOST\": \"h\",\n\t\t\"SECRET\": \"real\"\n\t}\n}"
        );
    }

    #[test]
    fn none_values_are_omitted() {
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [
            entry("APP", "HOST", Some(s("h")), false),
            entry("APP", "GONE", None, false),
            entry("", "FLAT_GONE", None, false),
            entry("EMPTY", "X", None, false),
        ];
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            fs::read_to_string(provider.path()).unwrap(),
            "{\n\t\"APP\": {\n\t\t\"HOST\": \"h\"\n\t}\n}"
        );
    }

    #[test]
    fn save_collision_flat_vs_section_both_orders() {
        let dir = temp_dir();
        let provider = dir.provider("{\"KEEP\":1}");
        let flat = entry("", "APP", Some(s("x")), false);
        let nested = entry("APP", "HOST", Some(s("y")), false);
        let expected = Err(ProviderError::KeyCollision {
            key: "APP".to_owned(),
        });
        assert_eq!(
            provider.save(&[flat.clone(), nested.clone()], SaveMode::Snapshot),
            expected
        );
        assert_eq!(provider.save(&[nested, flat], SaveMode::Snapshot), expected);
        assert_eq!(fs::read_to_string(provider.path()).unwrap(), "{\"KEEP\":1}");
    }

    #[test]
    fn keys_and_values_are_escaped() {
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [entry("", "Q\"K", Some(s("a\"b\n\\")), false)];
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        let text = fs::read_to_string(provider.path()).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            parsed.get("Q\"K"),
            Some(&Value::String("a\"b\n\\".to_owned()))
        );
    }

    #[test]
    fn round_trips_typed_values() {
        let dir = temp_dir();
        let provider = dir.provider("{}");
        let entries = [
            entry("APP", "NAME", Some(s("n")), false),
            entry("APP", "PORT", Some(ConfigValue::Int(-8080)), false),
            entry("APP", "RATIO", Some(ConfigValue::Float(0.25)), false),
            entry("APP", "ON", Some(ConfigValue::Bool(true)), false),
            entry("APP", "NIL", Some(ConfigValue::Null), false),
            entry(
                "APP",
                "S",
                Some(ConfigValue::StringList(vec!["x".into(), "y".into()])),
                false,
            ),
            entry("APP", "I", Some(ConfigValue::IntList(vec![1, 2])), false),
            entry(
                "APP",
                "F",
                Some(ConfigValue::FloatList(vec![0.5, 1.5])),
                false,
            ),
            entry(
                "APP",
                "B",
                Some(ConfigValue::BoolList(vec![true, false])),
                false,
            ),
            entry("", "TOP", Some(ConfigValue::Int(7)), false),
        ];
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        let loaded = provider.load().unwrap();
        for e in &entries {
            assert_eq!(loaded.get(&e.key), e.value.as_ref(), "{}", e.key);
        }
        assert_eq!(loaded.len(), entries.len());
    }

    #[test]
    fn render_writes_values_directly_in_insertion_order() {
        let entries = [
            entry("APP", "B", Some(ConfigValue::Int(1)), false),
            entry("", "TOP", Some(ConfigValue::UInt(u64::MAX)), false),
            entry("APP", "A", Some(ConfigValue::Float(3.0)), false),
            // A repeated field keeps its first position and takes the last value.
            entry("APP", "B", Some(ConfigValue::Int(2)), false),
            entry("APP", "E", Some(ConfigValue::IntList(vec![])), false),
            entry("APP", "N", Some(ConfigValue::Float(f64::NAN)), false),
            entry(
                "APP",
                "L",
                Some(ConfigValue::FloatList(vec![0.5, f64::INFINITY])),
                false,
            ),
            entry("APP", "K", Some(s("a\"b")), true),
        ];
        let snapshot = render(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            snapshot,
            "{
	\"APP\": {
		\"B\": 2,
		\"A\": 3.0,
		\"E\": [],
		\"N\": null,
		\"L\": [
			0.5,
			null
		],
		\"K\": \"a\\\"b\"
	},
	\"TOP\": 18446744073709551615
}"
        );
        let template = render(&entries, SaveMode::Template).unwrap();
        assert!(template.contains("\"K\": null"), "{template}");
    }

    #[test]
    fn template_secret_without_value_stays_visible_as_null() {
        // The manager passes a template secret with `value: None`.
        let entries = [
            entry("DB", "password", None, true),
            entry("DB", "host", Some(s("h")), false),
            entry("", "PLAIN", None, false),
        ];
        assert_eq!(
            render(&entries, SaveMode::Template).unwrap(),
            "{
	\"DB\": {
		\"password\": null,
		\"host\": \"h\"
	}
}"
        );
        // Outside a template an entry without a value is still omitted.
        assert_eq!(
            render(&entries, SaveMode::Snapshot).unwrap(),
            "{
	\"DB\": {
		\"host\": \"h\"
	}
}"
        );
    }

    #[test]
    fn save_with_overrides_path() {
        let dir = temp_dir();
        let provider = dir.provider("{\"ORIG\":1}");
        let other = dir.join("other.json");
        let entries = [entry("", "K", Some(s("v")), false)];
        provider
            .save_with(&entries, SaveMode::Snapshot, Some(&other), None)
            .unwrap();
        assert_eq!(fs::read_to_string(&other).unwrap(), "{\n\t\"K\": \"v\"\n}");
        assert_eq!(fs::read_to_string(provider.path()).unwrap(), "{\"ORIG\":1}");
        assert!(matches!(
            provider.save_with(
                &entries,
                SaveMode::Snapshot,
                Some(Path::new("a/../b")),
                None
            ),
            Err(ProviderError::PathTraversal { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        let path = dir.join("fresh.json");
        let entries = [entry("", "K", Some(s("v")), false)];
        let provider = JsonProvider::new("json").with_path(path.clone()).unwrap();
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let custom = dir.join("custom.json");
        provider
            .save_with(&entries, SaveMode::Snapshot, Some(&custom), Some(0o640))
            .unwrap();
        assert_eq!(
            fs::metadata(&custom).unwrap().permissions().mode() & 0o777,
            0o640
        );

        let configured = dir.join("configured.json");
        let provider = JsonProvider::new("json")
            .with_path(configured.clone())
            .unwrap()
            .with_file_mode(0o644)
            .unwrap();
        provider.save(&entries, SaveMode::Snapshot).unwrap();
        assert_eq!(
            fs::metadata(&configured).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_rejected_on_load_and_save() {
        let dir = temp_dir();
        let target = dir.join("target.json");
        fs::write(&target, "{\"A\":1}").unwrap();
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let provider = JsonProvider::new("json").with_path(link).unwrap();
        assert!(matches!(
            provider.load(),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        let entries = [entry("", "K", Some(s("v")), false)];
        assert!(matches!(
            provider.save(&entries, SaveMode::Snapshot),
            Err(ProviderError::SymlinkRejected { .. })
        ));
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"A\":1}");
    }
}

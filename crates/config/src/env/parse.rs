//! Parsing and writing of environment-file text.
//!
//! [`parse_dotenv`] reads `.env` text into a map, [`quote_dotenv_value`] is its
//! exact symmetric writer, and [`serialize_value`] renders a
//! [`ConfigValue`](crate::value::ConfigValue) as the text of a value. Nothing
//! here touches the filesystem, panics or logs a value.

use std::collections::BTreeMap;

use crate::value::ConfigValue;

/// Trims whitespace and the byte order mark, which a JavaScript `trim` also removes.
fn trim_ws(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// Reverses [`quote_dotenv_value`] for the inner text of a double-quoted value.
///
/// Exactly `\\` and `\"` are unescaped; any other backslash is kept, so a
/// hand-written `"dir\sub"` reads back unchanged.
fn unescape(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some('"' | '\\')) {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Reads a leading quoted value up to its closing quote.
///
/// Returns the quote character and the raw text between the quotes, but only
/// when the rest of the line is empty or whitespace followed by `#`. Inside
/// double quotes a backslash skips the next character, so `\"` does not close
/// the value; single quotes have no escapes. `None` means the value is not
/// quoted, is unterminated, or has trailing text that is not a comment.
fn quoted_with_comment(value: &str) -> Option<(char, &str)> {
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut chars = value.char_indices().skip(1);
    while let Some((index, c)) = chars.next() {
        if quote == '"' && c == '\\' {
            chars.next();
            continue;
        }
        if c == quote {
            let rest = value.get(index + 1..)?;
            let accepted = rest.is_empty()
                || (rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with('#'));
            return if accepted {
                value.get(1..index).map(|inner| (quote, inner))
            } else {
                None
            };
        }
    }
    None
}

/// Interprets the trimmed text after the first `=` of a line.
fn parse_value(value: &str) -> String {
    if let Some((quote, inner)) = quoted_with_comment(value) {
        return if quote == '"' {
            unescape(inner)
        } else {
            inner.to_owned()
        };
    }
    // Stripping both ends (rather than testing the length) keeps a lone quote
    // from being read as an empty quoted pair.
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return unescape(inner);
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.to_owned();
    }
    match comment_start(value) {
        Some(index) => value.get(..index).map_or(value, trim_ws).to_owned(),
        None => value.to_owned(),
    }
}

/// Byte index of the first whitespace character that is followed by `#`.
fn comment_start(value: &str) -> Option<usize> {
    let mut chars = value.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c.is_whitespace() && matches!(chars.peek(), Some((_, '#'))) {
            return Some(index);
        }
    }
    None
}

/// Removes a leading `export` keyword followed by whitespace from a key.
fn strip_export(key: &str) -> &str {
    match key.strip_prefix("export") {
        Some(rest) if rest.starts_with(char::is_whitespace) => trim_ws(rest),
        _ => key,
    }
}

/// Parses `.env` text into a map of raw string values.
///
/// Per line (split on `\n`, so `\r\n` is tolerated): the line is trimmed, blank
/// lines, `#` comment lines and lines without `=` are skipped, and the line is
/// split on the first `=`. The key and value are trimmed, a leading `export`
/// keyword followed by whitespace is removed from the key (`export KEY=v`
/// sets `KEY`), and a line with an empty key is skipped. Later duplicates win.
///
/// A value starting with `"` or `'` is read up to its closing quote and
/// accepted when the rest of the line is empty or whitespace followed by a
/// `#` comment. Inside double quotes only `\\` and `\"` are unescaped (other
/// backslashes are kept); single-quoted text is literal. Otherwise a value
/// that begins and ends with the same quote is stripped the same way (a lone
/// quote is not a pair), and an unquoted value loses an inline comment
/// starting at its first whitespace character (space, tab, ...) followed by
/// `#`.
///
/// # Examples
///
/// ```
/// use pawells_config::env::parse_dotenv;
///
/// let map = parse_dotenv("# note\nexport HOST=localhost\t# dev\nTOKEN=\"a # b\"\nPATH_=\"dir\\sub\"\n");
/// assert_eq!(map.get("HOST").map(String::as_str), Some("localhost"));
/// assert_eq!(map.get("TOKEN").map(String::as_str), Some("a # b"));
/// assert_eq!(map.get("PATH_").map(String::as_str), Some("dir\\sub"));
/// ```
#[must_use]
pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for raw_line in text.split('\n') {
        let line = trim_ws(raw_line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = strip_export(trim_ws(key));
        if key.is_empty() {
            continue;
        }
        result.insert(key.to_owned(), parse_value(trim_ws(value)));
    }
    result
}

/// Wraps a value in double quotes, escaping `\` and then `"`.
///
/// The single, unconditional quoting rule that [`parse_dotenv`] inverts exactly,
/// so values containing ` #`, leading or trailing spaces, quotes or backslashes
/// read back byte for byte. Line breaks are not handled here: a value that
/// contains a line feed or a carriage return does not survive the line-based
/// parser, and `EnvProvider`'s save rejects it with `ProviderError::InvalidValue`.
///
/// # Examples
///
/// ```
/// use pawells_config::env::quote_dotenv_value;
///
/// assert_eq!(quote_dotenv_value("a \"b\""), "\"a \\\"b\\\"\"");
/// assert_eq!(quote_dotenv_value(""), "\"\"");
/// ```
#[must_use]
pub fn quote_dotenv_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    push_quoted(&mut out, value);
    out
}

/// Appends the [`quote_dotenv_value`] form of `value` to `out`.
pub(crate) fn push_quoted(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        if matches!(c, '\\' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

/// Renders a value as the text of a `.env` value, before quoting.
///
/// `Null` is empty, scalars are their plain text and lists are compact JSON
/// (for example `["a","b"]`).
///
/// `ConfigValue` floats are finite by contract, but the function is
/// infallible, so a non-finite float is mapped rather than rejected: a
/// `Float` renders as Rust's `f64` text (`NaN`, `inf`, `-inf`) and a
/// non-finite `FloatList` element renders as `null`. Neither reads back as
/// the original value. The manager rejects non-finite values before a save.
///
/// # Examples
///
/// ```
/// use pawells_config::env::serialize_value;
/// use pawells_config::value::ConfigValue;
///
/// assert_eq!(serialize_value(&ConfigValue::Null), "");
/// assert_eq!(serialize_value(&ConfigValue::Int(42)), "42");
/// assert_eq!(
///     serialize_value(&ConfigValue::StringList(vec!["a".to_owned(), "b".to_owned()])),
///     "[\"a\",\"b\"]"
/// );
/// ```
#[must_use]
pub fn serialize_value(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Null => String::new(),
        ConfigValue::String(s) => s.clone(),
        ConfigValue::Int(i) => i.to_string(),
        ConfigValue::UInt(u) => u.to_string(),
        ConfigValue::Float(f) => f.to_string(),
        ConfigValue::Bool(b) => b.to_string(),
        // Lists are serialised straight from the slice. Strings, integers,
        // floats (a non-finite one as `null`) and booleans always serialise,
        // so the empty fallback is unreachable.
        ConfigValue::StringList(v) => serde_json::to_string(v).unwrap_or_default(),
        ConfigValue::IntList(v) => serde_json::to_string(v).unwrap_or_default(),
        ConfigValue::FloatList(v) => serde_json::to_string(v).unwrap_or_default(),
        ConfigValue::BoolList(v) => serde_json::to_string(v).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(map: &BTreeMap<String, String>, key: &str) -> String {
        map.get(key).cloned().unwrap()
    }

    #[test]
    fn parses_pairs() {
        let map = parse_dotenv("KEY=value\nPORT=3000");
        assert_eq!(get(&map, "KEY"), "value");
        assert_eq!(get(&map, "PORT"), "3000");
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn quote_handling() {
        assert_eq!(get(&parse_dotenv("V=\"hello world\""), "V"), "hello world");
        assert_eq!(get(&parse_dotenv("V='hello world'"), "V"), "hello world");
        assert_eq!(get(&parse_dotenv("M=\"value'"), "M"), "\"value'");
        assert_eq!(get(&parse_dotenv("E=\"\""), "E"), "");
        assert_eq!(get(&parse_dotenv("E=''"), "E"), "");
    }

    #[test]
    fn lone_quote_is_not_an_empty_pair() {
        assert_eq!(get(&parse_dotenv("D=\""), "D"), "\"");
        assert_eq!(get(&parse_dotenv("S='"), "S"), "'");
    }

    #[test]
    fn double_quote_escapes() {
        assert_eq!(
            get(&parse_dotenv(r#"V="a \"quoted\" word""#), "V"),
            "a \"quoted\" word"
        );
        assert_eq!(
            get(&parse_dotenv(r#"V="a \\backslash\\""#), "V"),
            "a \\backslash\\"
        );
        assert_eq!(get(&parse_dotenv(r#"V="dir\sub""#), "V"), r"dir\sub");
    }

    #[test]
    fn single_quotes_do_not_unescape() {
        assert_eq!(
            get(&parse_dotenv(r#"V='a \"quoted\" word'"#), "V"),
            r#"a \"quoted\" word"#
        );
    }

    #[test]
    fn quote_output_round_trips_exactly() {
        let original = "a value with \"quotes\", a \\backslash\\, and a space-# sequence #not-a-comment, plus  leading/trailing spaces  ";
        let text = format!("VALUE={}", quote_dotenv_value(original));
        assert_eq!(get(&parse_dotenv(&text), "VALUE"), original);
    }

    #[test]
    fn inline_comments() {
        assert_eq!(
            get(&parse_dotenv("HOST=localhost # comment"), "HOST"),
            "localhost"
        );
        assert_eq!(get(&parse_dotenv("COLOR=#FF0000"), "COLOR"), "#FF0000");
        assert_eq!(get(&parse_dotenv("S=\"my#secret\""), "S"), "my#secret");
    }

    #[test]
    fn comment_after_closing_quote() {
        let map =
            parse_dotenv("A=\"a\" # c\nB='b' # c\nC=\"a # not comment\"\nE=x # c\nG=\"a\"\t# tab");
        assert_eq!(get(&map, "A"), "a");
        assert_eq!(get(&map, "B"), "b");
        assert_eq!(get(&map, "C"), "a # not comment");
        assert_eq!(get(&map, "E"), "x");
        assert_eq!(get(&map, "G"), "a");
    }

    #[test]
    fn text_after_closing_quote_is_not_a_comment() {
        let map = parse_dotenv("D=\"a\"b\nH=\"a\"#c");
        assert_eq!(get(&map, "D"), "\"a\"b");
        assert_eq!(get(&map, "H"), "\"a\"#c");
    }

    #[test]
    fn unescapes_quoted_value_with_trailing_comment() {
        let map = parse_dotenv("F=\"a\\\\\" # c\nI=\"say \\\"hi\\\"\" # c");
        assert_eq!(get(&map, "F"), "a\\");
        assert_eq!(get(&map, "I"), "say \"hi\"");
    }

    #[test]
    fn crlf_line_endings() {
        let map = parse_dotenv("KEY1=value1\r\nKEY2=value2");
        assert_eq!(get(&map, "KEY1"), "value1");
        assert_eq!(get(&map, "KEY2"), "value2");
        let mixed = parse_dotenv("KEY1=value1\nKEY2=value2\r\nKEY3=value3");
        assert_eq!(mixed.len(), 3);
        assert_eq!(get(&mixed, "KEY3"), "value3");
    }

    #[test]
    fn blank_and_comment_lines_are_skipped() {
        assert_eq!(parse_dotenv("KEY1=value1\n\nKEY2=value2").len(), 2);
        assert_eq!(parse_dotenv("KEY1=value1\n   \nKEY2=value2").len(), 2);
        let map = parse_dotenv("# This is a comment\nKEY=value");
        assert_eq!(map.keys().collect::<Vec<_>>(), vec!["KEY"]);
        let indented = parse_dotenv("  # indented comment\nKEY=value");
        assert_eq!(indented.keys().collect::<Vec<_>>(), vec!["KEY"]);
    }

    #[test]
    fn edge_cases() {
        assert_eq!(get(&parse_dotenv("KEY=value=extra"), "KEY"), "value=extra");
        let no_equals = parse_dotenv("INVALID_NO_EQUALS\nKEY=value");
        assert_eq!(no_equals.keys().collect::<Vec<_>>(), vec!["KEY"]);
        let empty_key = parse_dotenv("=value\nKEY=value2");
        assert_eq!(empty_key.keys().collect::<Vec<_>>(), vec!["KEY"]);
        assert_eq!(get(&parse_dotenv("  KEY  =  value  "), "KEY"), "value");
    }

    #[test]
    fn duplicates_last_wins() {
        assert_eq!(get(&parse_dotenv("A=1\nA=2\nA=3"), "A"), "3");
    }

    #[test]
    fn non_ascii_is_safe() {
        let map = parse_dotenv("NAME=\"héllo ✓\" # ünï\nÜ=ß # c\nQ=\"é\\\"\nR=é\"");
        assert_eq!(get(&map, "NAME"), "héllo ✓");
        assert_eq!(get(&map, "Ü"), "ß");
        assert_eq!(get(&map, "Q"), "é\\");
        assert_eq!(get(&map, "R"), "é\"");
    }

    #[test]
    fn byte_order_mark_is_trimmed() {
        assert_eq!(get(&parse_dotenv("\u{feff}KEY=v"), "KEY"), "v");
    }

    #[test]
    fn quote_dotenv_value_cases() {
        assert_eq!(quote_dotenv_value("hello"), "\"hello\"");
        assert_eq!(quote_dotenv_value(""), "\"\"");
        assert_eq!(
            quote_dotenv_value("a \"quoted\" value"),
            "\"a \\\"quoted\\\" value\""
        );
        assert_eq!(quote_dotenv_value("dir\\sub"), "\"dir\\\\sub\"");
        assert_eq!(quote_dotenv_value("\""), "\"\\\"\"");
        assert_eq!(
            quote_dotenv_value("value #not-a-comment"),
            "\"value #not-a-comment\""
        );
    }

    #[test]
    fn serialize_value_cases() {
        assert_eq!(serialize_value(&ConfigValue::Null), "");
        assert_eq!(serialize_value(&ConfigValue::Bool(true)), "true");
        assert_eq!(serialize_value(&ConfigValue::Bool(false)), "false");
        assert_eq!(serialize_value(&ConfigValue::Int(42)), "42");
        assert_eq!(serialize_value(&ConfigValue::Float(-2.5)), "-2.5");
        assert_eq!(
            serialize_value(&ConfigValue::String("hello".to_owned())),
            "hello"
        );
        assert_eq!(
            serialize_value(&ConfigValue::StringList(vec![
                "a".to_owned(),
                "b".to_owned()
            ])),
            "[\"a\",\"b\"]"
        );
        assert_eq!(serialize_value(&ConfigValue::StringList(Vec::new())), "[]");
        assert_eq!(serialize_value(&ConfigValue::IntList(vec![1, 2])), "[1,2]");
        assert_eq!(
            serialize_value(&ConfigValue::FloatList(vec![1.5, 2.5])),
            "[1.5,2.5]"
        );
        assert_eq!(
            serialize_value(&ConfigValue::BoolList(vec![true, false])),
            "[true,false]"
        );
        // Escapes, a whole float and a non-finite element (written as `null`).
        assert_eq!(
            serialize_value(&ConfigValue::StringList(vec!["q\"\\".to_owned()])),
            "[\"q\\\"\\\\\"]"
        );
        assert_eq!(
            serialize_value(&ConfigValue::FloatList(vec![
                3.0,
                f64::NAN,
                f64::NEG_INFINITY
            ])),
            "[3.0,null,null]"
        );
        assert_eq!(
            serialize_value(&ConfigValue::IntList(vec![i64::MIN])),
            "[-9223372036854775808]"
        );
    }

    #[test]
    fn inline_comment_after_any_whitespace() {
        let map = parse_dotenv("A=x\t# tab\nB=y  # two\nC=z\u{a0}# nbsp\nD=w#no\nE=v # a # b");
        assert_eq!(get(&map, "A"), "x");
        assert_eq!(get(&map, "B"), "y");
        assert_eq!(get(&map, "C"), "z");
        assert_eq!(get(&map, "D"), "w#no");
        assert_eq!(get(&map, "E"), "v");
    }

    #[test]
    fn export_prefix_is_removed() {
        let map = parse_dotenv(
            "export A=1\nexport\tB=\"two\"\n  export   C = 3\nexported=4\nexport=5\nEXPORT D=6",
        );
        assert_eq!(get(&map, "A"), "1");
        assert_eq!(get(&map, "B"), "two");
        assert_eq!(get(&map, "C"), "3");
        assert_eq!(get(&map, "exported"), "4");
        assert_eq!(get(&map, "export"), "5");
        // Only the lower-case keyword is recognised.
        assert_eq!(get(&map, "EXPORT D"), "6");
        assert_eq!(map.len(), 6);
    }

    /// A fixed-seed xorshift64 generator, so the round-trip test is
    /// deterministic and needs no dependency.
    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
        }
    }

    /// Pieces that exercise every rule of the quoting codec: quotes, backslashes,
    /// comment markers, edge whitespace, `=`, non-ASCII text and nothing at all.
    const PIECES: [&str; 18] = [
        "\"", "'", "\\", "\\\\", "\\\"", " #", "#", " ", "\t", "=", "a", "Z9", "é", "✓", "日本",
        "😀", "  ", "",
    ];

    #[test]
    fn generated_values_round_trip_through_quote_and_parse() {
        let mut rng = XorShift(0x5EED_CAFE_F00D_0001);
        let mut seen_empty = false;
        for case in 0..2000 {
            let len = rng.below(12);
            let value: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            seen_empty |= value.is_empty();
            let text = format!("# header\nV={}\nNEXT=1", quote_dotenv_value(&value));
            let map = parse_dotenv(&text);
            assert_eq!(map.get("V"), Some(&value), "case {case}: {value:?}");
            assert_eq!(get(&map, "NEXT"), "1", "case {case}");
        }
        assert!(seen_empty);
    }
}

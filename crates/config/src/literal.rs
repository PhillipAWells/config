//! Literal parsing shared by the file-backed providers.
//!
//! [`parse_env_value`] is the best-effort typing of environment text;
//! `json_to_config_value` maps a `serde_json::Value` to a
//! [`ConfigValue`](crate::value::ConfigValue). The JSON provider writes values
//! directly, without a `Value` tree. Nothing here panics or logs a value.

use serde_json::Value;

use crate::value::ConfigValue;

/// True when the mantissa (the text before any `e`/`E`) has a digit 1-9.
///
/// Separates a genuine zero (`0`, `0.0`, `0e10`) from a non-zero literal that
/// underflows to zero once parsed (`1e-400`).
#[cfg(feature = "env")]
fn has_non_zero_mantissa(text: &str) -> bool {
    text.split(['e', 'E'])
        .next()
        .is_some_and(|mantissa| mantissa.bytes().any(|b| (b'1'..=b'9').contains(&b)))
}

/// True when the trimmed text could be a JSON literal this codec accepts: it
/// starts with `{`, `[` or `"`, is exactly `true`/`false`/`null`, or starts with
/// an optional `-` and an ASCII digit.
#[cfg(feature = "env")]
fn may_be_json(trimmed: &str) -> bool {
    if matches!(trimmed, "true" | "false" | "null") {
        return true;
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some('{' | '[' | '"') => true,
        Some(c) if c.is_ascii_digit() => true,
        Some('-') => chars.next().is_some_and(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// Types an environment variable's text as a [`ConfigValue`].
///
/// The untrimmed text is parsed as JSON on a best-effort basis and the original
/// text is returned as a `String` when that fails, so whitespace is never
/// stripped from a value that stays text. A fast path skips parsing when the
/// trimmed text cannot be JSON.
///
/// Booleans, `null` (to `Null`), strings, finite numbers and homogeneous scalar
/// arrays are typed. Objects, mixed or nested arrays, out-of-range numbers
/// (`1e400`) and underflowing numbers with a non-zero mantissa (`1e-400`) keep
/// the original text. A genuine zero (`0`, `0.0`) is numeric.
#[cfg(feature = "env")]
pub(crate) fn parse_env_value(text: &str) -> ConfigValue {
    if !may_be_json(text.trim()) {
        return ConfigValue::String(text.to_owned());
    }
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return ConfigValue::String(text.to_owned());
    };
    match json_to_config_value(parsed) {
        Some(ConfigValue::Float(f)) if f == 0.0 && has_non_zero_mantissa(text) => {
            ConfigValue::String(text.to_owned())
        }
        Some(value) => value,
        None => ConfigValue::String(text.to_owned()),
    }
}

/// Converts a JSON value to a [`ConfigValue`].
///
/// An integer that fits `i64` is `Int`; a `u64` above `i64::MAX` is `UInt`; any
/// other number is `Float`. An array becomes the matching list variant
/// when every element is a string, a boolean or a number; an empty array is an
/// empty `StringList`. Objects, mixed arrays, nested arrays, arrays holding
/// `null` and non-finite numbers return `None`. The value is taken by value so
/// strings move out of the parsed tree instead of being cloned.
pub(crate) fn json_to_config_value(value: Value) -> Option<ConfigValue> {
    match value {
        Value::Null => Some(ConfigValue::Null),
        Value::Bool(b) => Some(ConfigValue::Bool(b)),
        Value::String(s) => Some(ConfigValue::String(s)),
        Value::Number(_) => number_to_config_value(&value),
        Value::Array(items) => array_to_config_value(items),
        Value::Object(_) => None,
    }
}

fn number_to_config_value(value: &Value) -> Option<ConfigValue> {
    if let Some(i) = value.as_i64() {
        return Some(ConfigValue::Int(i));
    }
    if let Some(u) = value.as_u64() {
        return Some(ConfigValue::UInt(u));
    }
    value
        .as_f64()
        .filter(|f| f.is_finite())
        .map(ConfigValue::Float)
}

fn array_to_config_value(items: Vec<Value>) -> Option<ConfigValue> {
    match items.first() {
        None => Some(ConfigValue::StringList(Vec::new())),
        Some(Value::String(_)) => items
            .into_iter()
            .map(|v| match v {
                Value::String(s) => Some(s),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(ConfigValue::StringList),
        Some(Value::Bool(_)) => items
            .iter()
            .map(Value::as_bool)
            .collect::<Option<Vec<_>>>()
            .map(ConfigValue::BoolList),
        Some(Value::Number(_)) => {
            if let Some(ints) = items.iter().map(Value::as_i64).collect::<Option<Vec<_>>>() {
                return Some(ConfigValue::IntList(ints));
            }
            items
                .iter()
                .map(|v| match v {
                    Value::Number(_) => v.as_f64().filter(|f| f.is_finite()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .map(ConfigValue::FloatList)
        }
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_to_value_scalars() {
        assert_eq!(json_to_config_value(json!(null)), Some(ConfigValue::Null));
        assert_eq!(
            json_to_config_value(json!(true)),
            Some(ConfigValue::Bool(true))
        );
        assert_eq!(
            json_to_config_value(json!("x")),
            Some(ConfigValue::String("x".into()))
        );
        assert_eq!(json_to_config_value(json!(7)), Some(ConfigValue::Int(7)));
        assert_eq!(
            json_to_config_value(json!(1.5)),
            Some(ConfigValue::Float(1.5))
        );
    }

    #[test]
    fn json_u64_above_i64_max_is_uint() {
        let v = json!(u64::MAX);
        assert_eq!(json_to_config_value(v), Some(ConfigValue::UInt(u64::MAX)));
        let edge = json!(i64::MAX);
        assert_eq!(json_to_config_value(edge), Some(ConfigValue::Int(i64::MAX)));
    }

    #[test]
    fn json_object_and_mixed_arrays_are_none() {
        assert_eq!(json_to_config_value(json!({"a": 1})), None);
        assert_eq!(json_to_config_value(json!([1, "a"])), None);
        assert_eq!(json_to_config_value(json!([true, 1])), None);
        assert_eq!(json_to_config_value(json!([null])), None);
        assert_eq!(json_to_config_value(json!([[1]])), None);
        assert_eq!(json_to_config_value(json!([{"a": 1}])), None);
    }

    #[test]
    fn json_homogeneous_arrays() {
        assert_eq!(
            json_to_config_value(json!([])),
            Some(ConfigValue::StringList(vec![]))
        );
        assert_eq!(
            json_to_config_value(json!(["a", "b"])),
            Some(ConfigValue::StringList(vec!["a".into(), "b".into()]))
        );
        assert_eq!(
            json_to_config_value(json!([1, 2])),
            Some(ConfigValue::IntList(vec![1, 2]))
        );
        assert_eq!(
            json_to_config_value(json!([1.5, 2.0])),
            Some(ConfigValue::FloatList(vec![1.5, 2.0]))
        );
        assert_eq!(
            json_to_config_value(json!([1, 2.5])),
            Some(ConfigValue::FloatList(vec![1.0, 2.5]))
        );
        assert_eq!(
            json_to_config_value(json!([true, false])),
            Some(ConfigValue::BoolList(vec![true, false]))
        );
    }

    #[cfg(feature = "env")]
    mod env {
        use super::*;

        fn s(text: &str) -> ConfigValue {
            ConfigValue::String(text.to_owned())
        }

        #[test]
        fn typed_literals() {
            assert_eq!(parse_env_value("true"), ConfigValue::Bool(true));
            assert_eq!(parse_env_value("false"), ConfigValue::Bool(false));
            assert_eq!(parse_env_value("42"), ConfigValue::Int(42));
            assert_eq!(parse_env_value("-7"), ConfigValue::Int(-7));
            assert_eq!(parse_env_value("1.5"), ConfigValue::Float(1.5));
            assert_eq!(
                parse_env_value(r#"["a","b"]"#),
                ConfigValue::StringList(vec!["a".into(), "b".into()])
            );
            assert_eq!(parse_env_value("[1,2]"), ConfigValue::IntList(vec![1, 2]));
            assert_eq!(parse_env_value(r#""quoted""#), s("quoted"));
            assert_eq!(parse_env_value("null"), ConfigValue::Null);
        }

        #[test]
        fn plain_text_is_unchanged() {
            for text in ["hello world", "", " ", "-", "-x", "abc1", "True", "nul"] {
                assert_eq!(parse_env_value(text), s(text), "{text:?}");
            }
        }

        #[test]
        fn out_of_range_numbers_stay_strings() {
            assert_eq!(parse_env_value("1e400"), s("1e400"));
            assert_eq!(parse_env_value("-1e400"), s("-1e400"));
            assert_eq!(parse_env_value("1e-400"), s("1e-400"));
            assert_eq!(parse_env_value("-2.5e-400"), s("-2.5e-400"));
        }

        #[test]
        fn genuine_zero_is_numeric() {
            assert_eq!(parse_env_value("0"), ConfigValue::Int(0));
            assert_eq!(parse_env_value("0.0"), ConfigValue::Float(0.0));
            assert_eq!(parse_env_value("0e10"), ConfigValue::Float(0.0));
        }

        #[test]
        fn whitespace_parses_but_failures_keep_original() {
            assert_eq!(parse_env_value(" true"), ConfigValue::Bool(true));
            assert_eq!(parse_env_value(" 42 "), ConfigValue::Int(42));
            assert_eq!(parse_env_value(" [1 "), s(" [1 "));
            assert_eq!(parse_env_value(" 1e400 "), s(" 1e400 "));
            assert_eq!(parse_env_value("  12abc"), s("  12abc"));
        }

        #[test]
        fn objects_and_mixed_arrays_stay_strings() {
            for text in [
                r#"{"a":1}"#,
                r#"[1,"a"]"#,
                "[[1]]",
                "[null]",
                "[1,true]",
                "{",
                "[",
            ] {
                assert_eq!(parse_env_value(text), s(text), "{text:?}");
            }
        }

        #[test]
        fn big_integer_becomes_uint() {
            assert_eq!(
                parse_env_value("18446744073709551615"),
                ConfigValue::UInt(u64::MAX)
            );
            assert_eq!(
                parse_env_value("9223372036854775807"),
                ConfigValue::Int(i64::MAX)
            );
        }
    }
}

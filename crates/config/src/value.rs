//! Configuration values.
//!
//! [`ConfigValue`] is the closed wire enum every provider speaks. The
//! [`FromConfigValue`] and [`IntoConfigValue`] traits convert between it and
//! Rust types, and [`ValueError`] reports a failed conversion with type names
//! only, never the offending value.
//!
//! Numbers are lenient because environment text is untyped: an integer type
//! accepts `Int`, an integral in-range `Float` or a string that parses as an
//! integer. `bool` is strict; [`LenientBool`] and [`Text`] are opt-in wrappers.

use thiserror::Error;

/// A single configuration value.
///
/// Floats are finite; use [`ConfigValue::check_finite`] before storing a value
/// built from an arbitrary `f64`. An empty list is `StringList(vec![])` and
/// converts to any list type. There is no date variant: a date is an RFC 3339
/// `String`.
///
/// # Examples
///
/// ```
/// use pawells_config::value::ConfigValue;
///
/// let v = ConfigValue::Int(7);
/// assert_eq!(v.type_name(), "int");
/// assert!(v.check_finite().is_ok());
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    /// An explicitly absent value.
    Null,
    /// Text.
    String(String),
    /// A signed 64-bit integer.
    Int(i64),
    /// An unsigned 64-bit integer above `i64::MAX`.
    ///
    /// Every value that fits an `i64` is an `Int`, so the two never overlap and
    /// equality stays meaningful. [`IntoConfigValue`] for `u64` and the
    /// providers' number parsing follow this rule.
    UInt(u64),
    /// A finite 64-bit float.
    Float(f64),
    /// A boolean.
    Bool(bool),
    /// A list of strings. Also the representation of every empty list.
    StringList(Vec<String>),
    /// A list of integers.
    IntList(Vec<i64>),
    /// A list of finite floats.
    FloatList(Vec<f64>),
    /// A list of booleans.
    BoolList(Vec<bool>),
}

impl ConfigValue {
    /// Returns a short, value-free name of the variant, used in errors.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::value::ConfigValue;
    ///
    /// assert_eq!(ConfigValue::Null.type_name(), "null");
    /// assert_eq!(ConfigValue::StringList(vec![]).type_name(), "string list");
    /// ```
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::String(_) => "string",
            Self::Int(_) => "int",
            Self::UInt(_) => "uint",
            Self::Float(_) => "float",
            Self::Bool(_) => "bool",
            Self::StringList(_) => "string list",
            Self::IntList(_) => "int list",
            Self::FloatList(_) => "float list",
            Self::BoolList(_) => "bool list",
        }
    }

    /// Checks that every float in the value is finite.
    ///
    /// [`IntoConfigValue`] is infallible, so a `NaN` or infinite `f64` can be
    /// encoded; the manager calls this before storing a value.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::NonFinite`] if a `Float` or `FloatList` element is
    /// `NaN` or infinite.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::value::{ConfigValue, ValueError};
    ///
    /// assert_eq!(ConfigValue::Float(1.5).check_finite(), Ok(()));
    /// assert_eq!(
    ///     ConfigValue::Float(f64::NAN).check_finite(),
    ///     Err(ValueError::NonFinite)
    /// );
    /// ```
    pub fn check_finite(&self) -> Result<(), ValueError> {
        let finite = match self {
            Self::Float(f) => f.is_finite(),
            Self::FloatList(v) => v.iter().all(|f| f.is_finite()),
            _ => true,
        };
        if finite {
            Ok(())
        } else {
            Err(ValueError::NonFinite)
        }
    }
}

/// A failed conversion between a [`ConfigValue`] and a Rust type.
///
/// Carries type names only and never the offending value, so it is safe to log
/// for secret keys.
///
/// # Examples
///
/// ```
/// use pawells_config::value::{ConfigValue, FromConfigValue, ValueError};
///
/// let err = bool::from_config_value(&ConfigValue::Int(2)).unwrap_err();
/// assert_eq!(err, ValueError::TypeMismatch { expected: "bool", found: "int" });
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ValueError {
    /// The value has a type the target cannot be read from.
    #[error("type mismatch: expected {expected}, found {found}")]
    TypeMismatch {
        /// Name of the requested type.
        expected: &'static str,
        /// Name of the value's variant.
        found: &'static str,
    },
    /// The value is numeric but does not fit the target type.
    #[error("value out of range for {expected}")]
    OutOfRange {
        /// Name of the requested type.
        expected: &'static str,
    },
    /// The value is a `NaN` or infinite float.
    #[error("non-finite number")]
    NonFinite,
}

/// Reads a Rust type out of a [`ConfigValue`].
///
/// The crate implements it for a closed set of types: `bool`, `String`,
/// `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `usize`, `f64`,
/// [`LenientBool`], [`Text`], `Vec<String>`, `Vec<i64>`, `Vec<f64>`,
/// `Vec<bool>` and `Option<T>`. `f32`, `i128`, `u128`, `isize` and borrowed
/// `&str` are not in the set; read a wider type and narrow it. A caller may
/// implement the trait for its own types.
///
/// # Examples
///
/// ```
/// use pawells_config::value::{ConfigValue, FromConfigValue};
///
/// let v = ConfigValue::String("42".into());
/// assert_eq!(u16::from_config_value(&v), Ok(42));
/// ```
pub trait FromConfigValue: Sized {
    /// Name of the type, used as `expected` in errors.
    const TYPE_NAME: &'static str;

    /// Converts a value.
    ///
    /// # Errors
    ///
    /// Returns a [`ValueError`] when the value has the wrong type, is out of
    /// range for the target or is a non-finite float.
    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError>;
}

/// Encodes a Rust value as a [`ConfigValue`].
///
/// Implemented for every [`FromConfigValue`] type of this crate and for
/// `&str`.
///
/// Encoding is infallible; call [`ConfigValue::check_finite`] on the result when
/// the source can hold a non-finite float.
///
/// # Examples
///
/// ```
/// use pawells_config::value::{ConfigValue, IntoConfigValue};
///
/// assert_eq!(true.into_config_value(), ConfigValue::Bool(true));
/// assert_eq!(Vec::<i64>::new().into_config_value(), ConfigValue::StringList(vec![]));
/// ```
pub trait IntoConfigValue {
    /// Converts into a value.
    fn into_config_value(self) -> ConfigValue;
}

fn mismatch(expected: &'static str, value: &ConfigValue) -> ValueError {
    ValueError::TypeMismatch {
        expected,
        found: value.type_name(),
    }
}

/// True for an optional sign followed by at least one ASCII digit and nothing else.
fn is_integer_text(text: &str) -> bool {
    let digits = text
        .strip_prefix('-')
        .or_else(|| text.strip_prefix('+'))
        .unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Converts an integer to `f64` only when the conversion is exact.
///
/// Integers beyond 2^53 in magnitude are exact only when the dropped low bits
/// are zero; any other value would be rounded silently, so it is `None`.
fn exact_f64(i: i128) -> Option<f64> {
    let f = i as f64;
    // The cast back saturates, so a rounded value never compares equal.
    (f as i128 == i).then_some(f)
}

/// Widest-integer reading shared by every integer impl; the caller narrows.
fn to_i128(value: &ConfigValue, expected: &'static str) -> Result<i128, ValueError> {
    match value {
        ConfigValue::Int(i) => Ok(i128::from(*i)),
        ConfigValue::UInt(u) => Ok(i128::from(*u)),
        ConfigValue::Float(f) => {
            if !f.is_finite() {
                return Err(ValueError::NonFinite);
            }
            if f.fract() != 0.0 {
                return Err(mismatch(expected, value));
            }
            // 2^127 is the first positive value that does not fit an i128; the
            // magnitude check also rejects -2^127, which is a conservative bound.
            if f.abs() >= 1.701_411_834_604_692_3e38 {
                return Err(ValueError::OutOfRange { expected });
            }
            Ok(*f as i128)
        }
        ConfigValue::String(s) => match s.parse::<i128>() {
            Ok(i) => Ok(i),
            Err(_) if is_integer_text(s) => Err(ValueError::OutOfRange { expected }),
            Err(_) => Err(mismatch(expected, value)),
        },
        _ => Err(mismatch(expected, value)),
    }
}

macro_rules! impl_from_int {
    ($($ty:ty => $name:literal),* $(,)?) => {$(
        impl FromConfigValue for $ty {
            const TYPE_NAME: &'static str = $name;

            fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
                let wide = to_i128(value, Self::TYPE_NAME)?;
                <$ty>::try_from(wide).map_err(|_| ValueError::OutOfRange {
                    expected: Self::TYPE_NAME,
                })
            }
        }
    )*};
}

impl_from_int!(
    i8 => "i8",
    i16 => "i16",
    i32 => "i32",
    i64 => "i64",
    u8 => "u8",
    u16 => "u16",
    u32 => "u32",
    u64 => "u64",
    usize => "usize",
);

macro_rules! impl_into_int_lossless {
    ($($ty:ty),* $(,)?) => {$(
        impl IntoConfigValue for $ty {
            fn into_config_value(self) -> ConfigValue {
                ConfigValue::Int(i64::from(self))
            }
        }
    )*};
}

impl_into_int_lossless!(i8, i16, i32, i64, u8, u16, u32);

/// Values that fit an `i64` are an `Int`; larger ones are a `UInt`, so every
/// `u64` round-trips exactly.
impl IntoConfigValue for u64 {
    fn into_config_value(self) -> ConfigValue {
        match i64::try_from(self) {
            Ok(i) => ConfigValue::Int(i),
            Err(_) => ConfigValue::UInt(self),
        }
    }
}

/// See the `u64` impl for the encoding of values above `i64::MAX`.
impl IntoConfigValue for usize {
    fn into_config_value(self) -> ConfigValue {
        (self as u64).into_config_value()
    }
}

impl FromConfigValue for f64 {
    const TYPE_NAME: &'static str = "f64";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        let f = match value {
            ConfigValue::Int(i) => exact_f64(i128::from(*i)).ok_or(ValueError::OutOfRange {
                expected: Self::TYPE_NAME,
            })?,
            ConfigValue::UInt(u) => exact_f64(i128::from(*u)).ok_or(ValueError::OutOfRange {
                expected: Self::TYPE_NAME,
            })?,
            ConfigValue::Float(f) => *f,
            ConfigValue::String(s) => s
                .parse::<f64>()
                .map_err(|_| mismatch(Self::TYPE_NAME, value))?,
            _ => return Err(mismatch(Self::TYPE_NAME, value)),
        };
        if f.is_finite() {
            Ok(f)
        } else {
            Err(ValueError::NonFinite)
        }
    }
}

impl IntoConfigValue for f64 {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::Float(self)
    }
}

impl FromConfigValue for String {
    const TYPE_NAME: &'static str = "string";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::String(s) => Ok(s.clone()),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for String {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::String(self)
    }
}

/// Encodes a borrowed string as an owned `String`. There is no
/// [`FromConfigValue`] for `&str`: a read returns an owned value.
impl IntoConfigValue for &str {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::String(self.to_owned())
    }
}

impl FromConfigValue for bool {
    const TYPE_NAME: &'static str = "bool";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::Bool(b) => Ok(*b),
            ConfigValue::String(s) if s == "true" => Ok(true),
            ConfigValue::String(s) if s == "false" => Ok(false),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for bool {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::Bool(self)
    }
}

/// A lenient boolean, the analog of the TypeScript `ENV_BOOLEAN_SCHEMA_LENIENT`.
///
/// Accepts `Bool`, `Int(1)`, `Int(0)`, the strings `"1"` and `"0"`, and
/// `"true"`/`"false"` in any case. It does not accept `yes`/`no`/`on`/`off`.
///
/// # Examples
///
/// ```
/// use pawells_config::value::{ConfigValue, FromConfigValue, LenientBool};
///
/// let v = ConfigValue::String("TRUE".into());
/// assert_eq!(LenientBool::from_config_value(&v), Ok(LenientBool(true)));
/// let off = ConfigValue::String("0".into());
/// assert_eq!(LenientBool::from_config_value(&off), Ok(LenientBool(false)));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LenientBool(pub bool);

impl FromConfigValue for LenientBool {
    const TYPE_NAME: &'static str = "lenient bool";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::Bool(b) => Ok(Self(*b)),
            ConfigValue::Int(1) => Ok(Self(true)),
            ConfigValue::Int(0) => Ok(Self(false)),
            ConfigValue::String(s) if s == "1" => Ok(Self(true)),
            ConfigValue::String(s) if s == "0" => Ok(Self(false)),
            ConfigValue::String(s) if s.eq_ignore_ascii_case("true") => Ok(Self(true)),
            ConfigValue::String(s) if s.eq_ignore_ascii_case("false") => Ok(Self(false)),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for LenientBool {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::Bool(self.0)
    }
}

/// A string read from any scalar, rendered canonically.
///
/// Accepts `String`, `Int`, `UInt`, `Float` and `Bool`. It is lossy (`1e3`
/// reads back as `1000`) and opt-in. `Null` and lists are rejected. It encodes
/// as a `String`.
///
/// `Text` cannot recover the exact text of a secret that a provider typed on
/// load: a quoted value loses its quotes and a value that looks like a float
/// is re-rendered (`"1.50"` reads back as `1.5`). For a provider that supplies
/// secrets, load raw strings instead (`EnvProvider::raw_strings` with feature
/// `env`) and read the key as `String`.
///
/// # Examples
///
/// ```
/// use pawells_config::value::{ConfigValue, FromConfigValue, Text};
///
/// assert_eq!(
///     Text::from_config_value(&ConfigValue::Int(1000)),
///     Ok(Text("1000".into()))
/// );
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text(pub String);

impl FromConfigValue for Text {
    const TYPE_NAME: &'static str = "text";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::String(s) => Ok(Self(s.clone())),
            ConfigValue::Int(i) => Ok(Self(i.to_string())),
            ConfigValue::UInt(u) => Ok(Self(u.to_string())),
            ConfigValue::Float(f) if f.is_finite() => Ok(Self(f.to_string())),
            ConfigValue::Float(_) => Err(ValueError::NonFinite),
            ConfigValue::Bool(b) => Ok(Self(b.to_string())),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for Text {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::String(self.0)
    }
}

impl FromConfigValue for Vec<String> {
    const TYPE_NAME: &'static str = "string list";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::StringList(v) => Ok(v.clone()),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for Vec<String> {
    fn into_config_value(self) -> ConfigValue {
        ConfigValue::StringList(self)
    }
}

impl FromConfigValue for Vec<i64> {
    const TYPE_NAME: &'static str = "int list";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::IntList(v) => Ok(v.clone()),
            ConfigValue::StringList(v) if v.is_empty() => Ok(Vec::new()),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for Vec<i64> {
    fn into_config_value(self) -> ConfigValue {
        if self.is_empty() {
            ConfigValue::StringList(Vec::new())
        } else {
            ConfigValue::IntList(self)
        }
    }
}

impl FromConfigValue for Vec<f64> {
    const TYPE_NAME: &'static str = "float list";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::FloatList(v) => {
                if v.iter().all(|f| f.is_finite()) {
                    Ok(v.clone())
                } else {
                    Err(ValueError::NonFinite)
                }
            }
            ConfigValue::IntList(v) => v
                .iter()
                .map(|i| {
                    exact_f64(i128::from(*i)).ok_or(ValueError::OutOfRange {
                        expected: Self::TYPE_NAME,
                    })
                })
                .collect(),
            ConfigValue::StringList(v) if v.is_empty() => Ok(Vec::new()),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for Vec<f64> {
    fn into_config_value(self) -> ConfigValue {
        if self.is_empty() {
            ConfigValue::StringList(Vec::new())
        } else {
            ConfigValue::FloatList(self)
        }
    }
}

impl FromConfigValue for Vec<bool> {
    const TYPE_NAME: &'static str = "bool list";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::BoolList(v) => Ok(v.clone()),
            ConfigValue::StringList(v) if v.is_empty() => Ok(Vec::new()),
            _ => Err(mismatch(Self::TYPE_NAME, value)),
        }
    }
}

impl IntoConfigValue for Vec<bool> {
    fn into_config_value(self) -> ConfigValue {
        if self.is_empty() {
            ConfigValue::StringList(Vec::new())
        } else {
            ConfigValue::BoolList(self)
        }
    }
}

impl<T: FromConfigValue> FromConfigValue for Option<T> {
    const TYPE_NAME: &'static str = "option";

    fn from_config_value(value: &ConfigValue) -> Result<Self, ValueError> {
        match value {
            ConfigValue::Null => Ok(None),
            other => T::from_config_value(other).map(Some),
        }
    }
}

impl<T: IntoConfigValue> IntoConfigValue for Option<T> {
    fn into_config_value(self) -> ConfigValue {
        match self {
            Some(v) => v.into_config_value(),
            None => ConfigValue::Null,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> ConfigValue {
        ConfigValue::String(text.to_owned())
    }

    #[test]
    fn strict_bool_table() {
        let cases: Vec<(ConfigValue, Result<bool, ValueError>)> = vec![
            (ConfigValue::Bool(true), Ok(true)),
            (ConfigValue::Bool(false), Ok(false)),
            (s("true"), Ok(true)),
            (s("false"), Ok(false)),
            (s("TRUE"), Err(mismatch("bool", &s("")))),
            (s("1"), Err(mismatch("bool", &s("")))),
            (s("yes"), Err(mismatch("bool", &s("")))),
            (
                ConfigValue::Int(1),
                Err(ValueError::TypeMismatch {
                    expected: "bool",
                    found: "int",
                }),
            ),
            (
                ConfigValue::Null,
                Err(ValueError::TypeMismatch {
                    expected: "bool",
                    found: "null",
                }),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(bool::from_config_value(&input), expected, "{input:?}");
        }
    }

    #[test]
    fn lenient_bool_table() {
        let ok: Vec<(ConfigValue, bool)> = vec![
            (ConfigValue::Bool(true), true),
            (ConfigValue::Int(1), true),
            (ConfigValue::Int(0), false),
            (s("1"), true),
            (s("0"), false),
            (s("true"), true),
            (s("True"), true),
            (s("FALSE"), false),
            (s("fAlSe"), false),
        ];
        for (input, expected) in ok {
            assert_eq!(
                LenientBool::from_config_value(&input),
                Ok(LenientBool(expected)),
                "{input:?}"
            );
        }
        let bad = [
            s("yes"),
            s("no"),
            s("on"),
            s("off"),
            s("2"),
            s(""),
            s(" true"),
            ConfigValue::Int(2),
            ConfigValue::Float(1.0),
            ConfigValue::Null,
        ];
        for input in bad {
            assert!(LenientBool::from_config_value(&input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn int_range_errors() {
        assert_eq!(
            i32::from_config_value(&ConfigValue::Int(i64::from(i32::MAX) + 1)),
            Err(ValueError::OutOfRange { expected: "i32" })
        );
        assert_eq!(i32::from_config_value(&ConfigValue::Int(-5)), Ok(-5));
        assert_eq!(
            u16::from_config_value(&ConfigValue::Int(65_536)),
            Err(ValueError::OutOfRange { expected: "u16" })
        );
        assert_eq!(
            u16::from_config_value(&ConfigValue::Int(65_535)),
            Ok(65_535)
        );
        assert_eq!(
            u32::from_config_value(&ConfigValue::Int(-1)),
            Err(ValueError::OutOfRange { expected: "u32" })
        );
        assert_eq!(
            u64::from_config_value(&ConfigValue::Int(-1)),
            Err(ValueError::OutOfRange { expected: "u64" })
        );
        assert_eq!(
            usize::from_config_value(&s("-3")),
            Err(ValueError::OutOfRange { expected: "usize" })
        );
        // Beyond i64 but a valid integer text.
        assert_eq!(
            i64::from_config_value(&s("9223372036854775808")),
            Err(ValueError::OutOfRange { expected: "i64" })
        );
        assert_eq!(
            u64::from_config_value(&s("18446744073709551615")),
            Ok(u64::MAX)
        );
        // Beyond i128 is still a range error, not a type error.
        assert_eq!(
            i64::from_config_value(&s("99999999999999999999999999999999999999999999")),
            Err(ValueError::OutOfRange { expected: "i64" })
        );
        assert_eq!(
            i64::from_config_value(&ConfigValue::Float(1e30)),
            Err(ValueError::OutOfRange { expected: "i64" })
        );
        assert_eq!(
            i64::from_config_value(&ConfigValue::Float(1e300)),
            Err(ValueError::OutOfRange { expected: "i64" })
        );
    }

    #[test]
    fn small_integer_types_and_borrowed_str() {
        assert_eq!(i8::from_config_value(&ConfigValue::Int(-128)), Ok(-128));
        assert_eq!(
            i8::from_config_value(&ConfigValue::Int(128)),
            Err(ValueError::OutOfRange { expected: "i8" })
        );
        assert_eq!(i16::from_config_value(&s("-300")), Ok(-300));
        assert_eq!(
            i16::from_config_value(&ConfigValue::Int(40_000)),
            Err(ValueError::OutOfRange { expected: "i16" })
        );
        assert_eq!(u8::from_config_value(&ConfigValue::Float(255.0)), Ok(255));
        assert_eq!(
            u8::from_config_value(&ConfigValue::Int(-1)),
            Err(ValueError::OutOfRange { expected: "u8" })
        );
        assert_eq!(
            u8::from_config_value(&ConfigValue::Bool(true)),
            Err(ValueError::TypeMismatch {
                expected: "u8",
                found: "bool"
            })
        );
        assert_eq!((-5_i8).into_config_value(), ConfigValue::Int(-5));
        assert_eq!(300_i16.into_config_value(), ConfigValue::Int(300));
        assert_eq!(7_u8.into_config_value(), ConfigValue::Int(7));
        assert_eq!("borrowed".into_config_value(), s("borrowed"));
    }

    #[test]
    fn integer_to_f64_must_be_exact() {
        let limit = 1_i64 << 53;
        assert_eq!(
            f64::from_config_value(&ConfigValue::Int(limit)),
            Ok(9_007_199_254_740_992.0)
        );
        assert_eq!(
            f64::from_config_value(&ConfigValue::Int(-limit)),
            Ok(-9_007_199_254_740_992.0)
        );
        // 2^53 + 2 is representable; 2^53 + 1 would round.
        assert_eq!(
            f64::from_config_value(&ConfigValue::Int(limit + 2)),
            Ok(9_007_199_254_740_994.0)
        );
        let out = Err(ValueError::OutOfRange { expected: "f64" });
        assert_eq!(f64::from_config_value(&ConfigValue::Int(limit + 1)), out);
        assert_eq!(f64::from_config_value(&ConfigValue::Int(i64::MAX)), out);
        assert_eq!(
            f64::from_config_value(&ConfigValue::Int(i64::MIN)),
            Ok(-9_223_372_036_854_775_808.0)
        );
        assert_eq!(f64::from_config_value(&ConfigValue::UInt(u64::MAX)), out);
        assert_eq!(
            f64::from_config_value(&ConfigValue::UInt(1 << 63)),
            Ok(9_223_372_036_854_775_808.0)
        );
        assert_eq!(
            Vec::<f64>::from_config_value(&ConfigValue::IntList(vec![1, limit + 1])),
            Err(ValueError::OutOfRange {
                expected: "float list"
            })
        );
        assert_eq!(
            Vec::<f64>::from_config_value(&ConfigValue::IntList(vec![1, limit])),
            Ok(vec![1.0, 9_007_199_254_740_992.0])
        );
    }

    #[test]
    fn type_name_constants_name_the_error_target() {
        assert_eq!(
            String::from_config_value(&ConfigValue::Int(1)),
            Err(mismatch(String::TYPE_NAME, &ConfigValue::Int(1)))
        );
        assert_eq!(
            u16::from_config_value(&ConfigValue::Int(-1)),
            Err(ValueError::OutOfRange {
                expected: u16::TYPE_NAME
            })
        );
        assert_eq!(<Vec<bool>>::TYPE_NAME, "bool list");
        assert_eq!(<Option<u16>>::TYPE_NAME, "option");
    }

    #[test]
    fn integral_float_to_int() {
        assert_eq!(i64::from_config_value(&ConfigValue::Float(3.0)), Ok(3));
        assert_eq!(i32::from_config_value(&ConfigValue::Float(-0.0)), Ok(0));
        assert_eq!(
            u16::from_config_value(&ConfigValue::Float(8080.0)),
            Ok(8080)
        );
        assert_eq!(
            i64::from_config_value(&ConfigValue::Float(3.5)),
            Err(ValueError::TypeMismatch {
                expected: "i64",
                found: "float"
            })
        );
        assert_eq!(
            u16::from_config_value(&ConfigValue::Float(70_000.0)),
            Err(ValueError::OutOfRange { expected: "u16" })
        );
    }

    #[test]
    fn numeric_strings() {
        assert_eq!(i64::from_config_value(&s("42")), Ok(42));
        assert_eq!(i64::from_config_value(&s("-42")), Ok(-42));
        assert_eq!(i64::from_config_value(&s("+7")), Ok(7));
        assert_eq!(u16::from_config_value(&s("8080")), Ok(8080));
        assert_eq!(f64::from_config_value(&s("1.5")), Ok(1.5));
        assert_eq!(f64::from_config_value(&s("1e3")), Ok(1000.0));
        assert_eq!(f64::from_config_value(&s("7")), Ok(7.0));
        assert_eq!(f64::from_config_value(&ConfigValue::Int(2)), Ok(2.0));
        for bad in ["", " 1", "1 ", "1.0", "abc", "0x10", "-", "1_000"] {
            assert_eq!(
                i64::from_config_value(&s(bad)),
                Err(ValueError::TypeMismatch {
                    expected: "i64",
                    found: "string"
                }),
                "{bad:?}"
            );
        }
        assert!(f64::from_config_value(&s("abc")).is_err());
        assert!(i64::from_config_value(&ConfigValue::Bool(true)).is_err());
        assert!(f64::from_config_value(&ConfigValue::Bool(true)).is_err());
    }

    #[test]
    fn non_finite_floats_rejected() {
        for f in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                f64::from_config_value(&ConfigValue::Float(f)),
                Err(ValueError::NonFinite)
            );
            assert_eq!(
                i64::from_config_value(&ConfigValue::Float(f)),
                Err(ValueError::NonFinite)
            );
            assert_eq!(
                Text::from_config_value(&ConfigValue::Float(f)),
                Err(ValueError::NonFinite)
            );
            assert_eq!(
                Vec::<f64>::from_config_value(&ConfigValue::FloatList(vec![1.0, f])),
                Err(ValueError::NonFinite)
            );
            assert_eq!(
                f.into_config_value().check_finite(),
                Err(ValueError::NonFinite)
            );
            assert_eq!(
                ConfigValue::FloatList(vec![0.0, f]).check_finite(),
                Err(ValueError::NonFinite)
            );
        }
        for text in ["nan", "inf", "-inf", "infinity", "1e999"] {
            assert_eq!(
                f64::from_config_value(&s(text)),
                Err(ValueError::NonFinite),
                "{text}"
            );
        }
        assert_eq!(ConfigValue::Float(1.0).check_finite(), Ok(()));
        assert_eq!(ConfigValue::Null.check_finite(), Ok(()));
    }

    #[test]
    fn null_to_option_none() {
        assert_eq!(
            Option::<String>::from_config_value(&ConfigValue::Null),
            Ok(None)
        );
        assert_eq!(
            Option::<i64>::from_config_value(&ConfigValue::Null),
            Ok(None)
        );
        assert_eq!(
            Option::<Vec<bool>>::from_config_value(&ConfigValue::Null),
            Ok(None)
        );
        assert_eq!(Option::<i64>::from_config_value(&s("5")), Ok(Some(5)));
        assert_eq!(
            Option::<bool>::from_config_value(&s("maybe")),
            Err(ValueError::TypeMismatch {
                expected: "bool",
                found: "string"
            })
        );
        assert_eq!(None::<i64>.into_config_value(), ConfigValue::Null);
        assert_eq!(Some(5_i64).into_config_value(), ConfigValue::Int(5));
        // Non-option targets reject Null.
        assert!(String::from_config_value(&ConfigValue::Null).is_err());
        assert!(i64::from_config_value(&ConfigValue::Null).is_err());
    }

    #[test]
    fn empty_list_converts_to_every_list_type() {
        let empty = ConfigValue::StringList(Vec::new());
        assert_eq!(Vec::<String>::from_config_value(&empty), Ok(vec![]));
        assert_eq!(Vec::<i64>::from_config_value(&empty), Ok(vec![]));
        assert_eq!(Vec::<f64>::from_config_value(&empty), Ok(vec![]));
        assert_eq!(Vec::<bool>::from_config_value(&empty), Ok(vec![]));
        assert_eq!(Vec::<String>::new().into_config_value(), empty);
        assert_eq!(Vec::<i64>::new().into_config_value(), empty);
        assert_eq!(Vec::<f64>::new().into_config_value(), empty);
        assert_eq!(Vec::<bool>::new().into_config_value(), empty);
        // A non-empty string list is not an int list.
        assert!(Vec::<i64>::from_config_value(&ConfigValue::StringList(vec!["1".into()])).is_err());
        assert!(Vec::<bool>::from_config_value(&s("true")).is_err());
    }

    #[test]
    fn list_round_trips() {
        let strings = vec!["a".to_owned(), "b".to_owned()];
        let v = strings.clone().into_config_value();
        assert_eq!(v, ConfigValue::StringList(strings.clone()));
        assert_eq!(Vec::<String>::from_config_value(&v), Ok(strings));
        let v = vec![1_i64, 2].into_config_value();
        assert_eq!(v, ConfigValue::IntList(vec![1, 2]));
        assert_eq!(Vec::<i64>::from_config_value(&v), Ok(vec![1, 2]));
        assert_eq!(Vec::<f64>::from_config_value(&v), Ok(vec![1.0, 2.0]));
        let v = vec![0.5_f64].into_config_value();
        assert_eq!(v, ConfigValue::FloatList(vec![0.5]));
        assert_eq!(Vec::<f64>::from_config_value(&v), Ok(vec![0.5]));
        let v = vec![true, false].into_config_value();
        assert_eq!(v, ConfigValue::BoolList(vec![true, false]));
        assert_eq!(Vec::<bool>::from_config_value(&v), Ok(vec![true, false]));
    }

    #[test]
    fn strict_string() {
        assert_eq!(String::from_config_value(&s("x")), Ok("x".to_owned()));
        for bad in [
            ConfigValue::Int(1),
            ConfigValue::Float(1.0),
            ConfigValue::Bool(true),
            ConfigValue::Null,
        ] {
            assert!(String::from_config_value(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn text_coercion() {
        let cases = [
            (s("abc"), "abc"),
            (ConfigValue::Int(-4), "-4"),
            (ConfigValue::Float(1000.0), "1000"),
            (ConfigValue::Float(1.5), "1.5"),
            (ConfigValue::Bool(true), "true"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                Text::from_config_value(&input),
                Ok(Text(expected.to_owned())),
                "{input:?}"
            );
        }
        assert!(Text::from_config_value(&ConfigValue::Null).is_err());
        assert!(Text::from_config_value(&ConfigValue::IntList(vec![1])).is_err());
        assert_eq!(Text("x".into()).into_config_value(), s("x"));
    }

    #[test]
    fn encoding_integers() {
        assert_eq!(7_i32.into_config_value(), ConfigValue::Int(7));
        assert_eq!(7_u16.into_config_value(), ConfigValue::Int(7));
        assert_eq!(7_u32.into_config_value(), ConfigValue::Int(7));
        assert_eq!(7_usize.into_config_value(), ConfigValue::Int(7));
        assert_eq!(u64::MAX.into_config_value(), ConfigValue::UInt(u64::MAX));
        assert_eq!(
            (i64::MAX as u64).into_config_value(),
            ConfigValue::Int(i64::MAX)
        );
        assert_eq!(
            u64::from_config_value(&u64::MAX.into_config_value()),
            Ok(u64::MAX)
        );
        assert_eq!(
            usize::from_config_value(&u64::MAX.into_config_value()),
            usize::try_from(u64::MAX).map_err(|_| ValueError::OutOfRange { expected: "usize" })
        );
        assert_eq!(
            i64::from_config_value(&ConfigValue::UInt(u64::MAX)),
            Err(ValueError::OutOfRange { expected: "i64" })
        );
        assert_eq!(
            Text::from_config_value(&ConfigValue::UInt(u64::MAX)),
            Ok(Text(u64::MAX.to_string()))
        );
        assert_eq!(ConfigValue::UInt(1).type_name(), "uint");
        assert_eq!(true.into_config_value(), ConfigValue::Bool(true));
        assert_eq!("x".to_owned().into_config_value(), s("x"));
        assert_eq!(
            LenientBool(true).into_config_value(),
            ConfigValue::Bool(true)
        );
    }

    #[test]
    fn error_display_never_contains_the_value() {
        let secret = "s3cr3t-value-123";
        let inputs = [
            s(secret),
            s("99999999999999999999999999999999999999999999"),
            ConfigValue::StringList(vec![secret.to_owned()]),
        ];
        for input in &inputs {
            let errors = [
                bool::from_config_value(input).err(),
                i64::from_config_value(input).err(),
                u16::from_config_value(input).err(),
                f64::from_config_value(input).err(),
                LenientBool::from_config_value(input).err(),
                Vec::<i64>::from_config_value(input).err(),
                Option::<i64>::from_config_value(input).err(),
            ];
            for err in errors.into_iter().flatten() {
                for rendered in [err.to_string(), format!("{err:?}")] {
                    assert!(!rendered.contains(secret), "{rendered}");
                    assert!(!rendered.contains("999999"), "{rendered}");
                }
            }
        }
        assert_eq!(
            ValueError::OutOfRange { expected: "u16" }.to_string(),
            "value out of range for u16"
        );
        assert_eq!(
            ValueError::TypeMismatch {
                expected: "bool",
                found: "int"
            }
            .to_string(),
            "type mismatch: expected bool, found int"
        );
        assert_eq!(ValueError::NonFinite.to_string(), "non-finite number");
    }

    #[test]
    fn type_names() {
        let cases = [
            (ConfigValue::Null, "null"),
            (s(""), "string"),
            (ConfigValue::Int(0), "int"),
            (ConfigValue::Float(0.0), "float"),
            (ConfigValue::Bool(true), "bool"),
            (ConfigValue::StringList(vec![]), "string list"),
            (ConfigValue::IntList(vec![]), "int list"),
            (ConfigValue::FloatList(vec![]), "float list"),
            (ConfigValue::BoolList(vec![]), "bool list"),
        ];
        for (v, name) in cases {
            assert_eq!(v.type_name(), name);
        }
    }
}

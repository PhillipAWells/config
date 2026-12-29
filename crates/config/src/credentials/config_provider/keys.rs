//! The provider's key-safety rule.

use crate::error::ProviderError;

/// Checks one key segment: the credential key or an allowlisted config key.
///
/// A segment must be non-empty, not whitespace-only, free of `/`, `\` and
/// control characters ([`char::is_control`]: C0, DEL and C1, which includes
/// NUL, line breaks and the ESC of ANSI sequences), and not exactly `..`.
/// The credential store accepts any key that is non-empty, at most 1024
/// bytes and NUL-free, so this stricter rule belongs to the provider: it
/// stops a config key from escaping its credential key or colliding with
/// another segment, and keeps control characters out of the key that
/// [`ProviderError::InvalidKey`] echoes into messages and logs.
///
/// This checks one segment on its own. The length limit of the joined storage
/// key `<credential key>/<config key>` (at most 1024 bytes) is checked by
/// `CredentialConfigProvider::new`, `allow` and `allow_keys`, which know both
/// parts.
///
/// # Errors
///
/// [`ProviderError::InvalidKey`] naming the rejected segment.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::validate_segment;
///
/// assert!(validate_segment("DB_PASSWORD").is_ok());
/// assert!(validate_segment("db.password").is_ok());
/// for bad in ["", "  ", "a/b", "a\\b", "..", "a\nb", "a\u{1b}[31m"] {
///     assert!(validate_segment(bad).is_err(), "{bad:?}");
/// }
/// assert!(validate_segment("...").is_ok());
/// ```
pub fn validate_segment(segment: &str) -> Result<(), ProviderError> {
    let unsafe_segment = segment.trim().is_empty()
        || segment.contains('/')
        || segment.contains('\\')
        || segment == ".."
        || segment.chars().any(char::is_control);
    if unsafe_segment {
        Err(ProviderError::InvalidKey {
            key: segment.to_owned(),
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_rejects_exactly_the_listed_shapes() {
        for bad in [
            "",
            " ",
            "\t\n",
            "a/b",
            "/a",
            "a/",
            "a\\b",
            "..",
            "a/..",
            "\\",
            "a\nb",
            "a\u{1b}[31m",
            "a\0b",
            "\u{7f}",
            "a\rb",
            "a\tb",
            "a\u{85}b",
        ] {
            assert!(validate_segment(bad).is_err(), "{bad:?}");
        }
        for good in [
            "a", "A_B", "a.b", "...", ".a", "a b", " a ", "ä", "a:b", "a-b",
        ] {
            assert!(validate_segment(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn the_error_names_the_segment_only() {
        assert_eq!(
            validate_segment("a/b"),
            Err(ProviderError::InvalidKey {
                key: "a/b".to_owned()
            })
        );
    }
}

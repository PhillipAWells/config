//! Key and namespace validation.
//!
//! [`validate_key`] is the single predicate for key validity; every provider
//! calls it so all providers accept and reject the same keys. Only emptiness,
//! length and NUL are restricted: `/`, `\`, `.`, `..` and non-ASCII text are
//! valid. Rejection reasons are fixed text; the key is never echoed.

use crate::credentials::error::CredentialStoreError;

/// Maximum length of a key in UTF-8 bytes.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::MAX_KEY_BYTES;
///
/// assert_eq!(MAX_KEY_BYTES, 1024);
/// ```
pub const MAX_KEY_BYTES: usize = 1024;

/// Maximum length of a namespace of
/// [`NamespacedCredentialStore`](crate::credentials::NamespacedCredentialStore)
/// in UTF-8 bytes.
///
/// A namespaced view qualifies every key as `<namespace>.<key>`, so its
/// longest bare key is [`MAX_KEY_BYTES`] less the namespace length and one
/// byte for the separator: at least 767 bytes for one level of namespacing.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::{MAX_KEY_BYTES, MAX_NAMESPACE_BYTES};
///
/// assert_eq!(MAX_NAMESPACE_BYTES, 256);
/// assert_eq!(MAX_KEY_BYTES - (MAX_NAMESPACE_BYTES + 1), 767);
/// ```
pub const MAX_NAMESPACE_BYTES: usize = 256;

/// The registry label of the default namespace (the empty string).
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::DEFAULT_NAMESPACE;
///
/// assert_eq!(DEFAULT_NAMESPACE, "");
/// ```
pub const DEFAULT_NAMESPACE: &str = "";

/// The separator between a namespace and a bare key (`<namespace>.<key>`).
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::NAMESPACE_SEPARATOR;
///
/// assert_eq!(NAMESPACE_SEPARATOR, '.');
/// ```
pub const NAMESPACE_SEPARATOR: char = '.';

/// Checks that `key` is non-empty, at most [`MAX_KEY_BYTES`] bytes and
/// contains no NUL.
///
/// # Errors
///
/// [`CredentialStoreError::InvalidKey`] with reason `"empty"`, `"too long"`
/// or `"contains NUL"`. The key text is never echoed.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::validate_key;
///
/// assert!(validate_key("app/db.password").is_ok());
/// assert!(validate_key("").is_err());
/// ```
pub fn validate_key(key: &str) -> Result<(), CredentialStoreError> {
    if key.is_empty() {
        return Err(CredentialStoreError::InvalidKey { reason: "empty" });
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(CredentialStoreError::InvalidKey { reason: "too long" });
    }
    if key.contains('\0') {
        return Err(CredentialStoreError::InvalidKey {
            reason: "contains NUL",
        });
    }
    Ok(())
}

/// Checks that `namespace` is non-empty, at most [`MAX_NAMESPACE_BYTES`]
/// bytes and contains no `.`.
///
/// There is no other restriction.
///
/// # Errors
///
/// [`CredentialStoreError::NamespaceInvalid`] with reason `"empty"`,
/// `"too long"` or `"contains a dot"`. The namespace is not echoed.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::validate_namespace;
///
/// assert!(validate_namespace("prod").is_ok());
/// assert!(validate_namespace("a.b").is_err());
/// ```
pub fn validate_namespace(namespace: &str) -> Result<(), CredentialStoreError> {
    if namespace.is_empty() {
        return Err(CredentialStoreError::NamespaceInvalid { reason: "empty" });
    }
    if namespace.len() > MAX_NAMESPACE_BYTES {
        return Err(CredentialStoreError::NamespaceInvalid { reason: "too long" });
    }
    if namespace.contains(NAMESPACE_SEPARATOR) {
        return Err(CredentialStoreError::NamespaceInvalid {
            reason: "contains a dot",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid_key(key: &str) -> &'static str {
        match validate_key(key) {
            Err(CredentialStoreError::InvalidKey { reason }) => reason,
            other => panic!("expected InvalidKey, got {other:?}"),
        }
    }

    #[test]
    fn key_rejections_use_fixed_reasons() {
        assert_eq!(invalid_key(""), "empty");
        assert_eq!(invalid_key("a\0b"), "contains NUL");
        assert_eq!(invalid_key("\0"), "contains NUL");
        assert_eq!(invalid_key(&"a".repeat(MAX_KEY_BYTES + 1)), "too long");
    }

    #[test]
    fn key_length_boundary_is_in_bytes() {
        assert!(validate_key(&"a".repeat(MAX_KEY_BYTES)).is_ok());
        assert!(validate_key(&"a".repeat(MAX_KEY_BYTES + 1)).is_err());
        // 512 two-byte scalars are exactly 1024 bytes; 513 are 1026.
        assert!(validate_key(&"é".repeat(512)).is_ok());
        assert_eq!(invalid_key(&"é".repeat(513)), "too long");
    }

    #[test]
    fn key_accepts_everything_else() {
        for key in [
            "a", "/", "\\", "..", ".", "a/b", "a\\b", "../x", " ", "ключ", "鍵", "🔑", "a.b.c",
        ] {
            assert!(validate_key(key).is_ok(), "{key:?}");
        }
    }

    #[test]
    fn key_error_does_not_echo_the_key() {
        let key = format!("secret-ish\0{}", "k".repeat(2));
        let error = validate_key(&key).unwrap_err();
        assert!(!error.to_string().contains("secret-ish"));
        assert!(!format!("{error:?}").contains("secret-ish"));
    }

    #[test]
    fn namespace_table() {
        assert!(validate_namespace("prod").is_ok());
        assert!(validate_namespace("a/b").is_ok());
        assert!(validate_namespace("ключ").is_ok());
        assert!(validate_namespace(&"n".repeat(MAX_NAMESPACE_BYTES)).is_ok());
        // 128 two-byte scalars are exactly 256 bytes; 129 are 258.
        assert!(validate_namespace(&"é".repeat(128)).is_ok());
        for long in [
            "n".repeat(MAX_NAMESPACE_BYTES + 1),
            "é".repeat(129),
            "n".repeat(5000),
        ] {
            assert_eq!(
                validate_namespace(&long),
                Err(CredentialStoreError::NamespaceInvalid { reason: "too long" })
            );
        }
        assert_eq!(
            validate_namespace(""),
            Err(CredentialStoreError::NamespaceInvalid { reason: "empty" })
        );
        for bad in [".", "a.b", ".a", "a."] {
            assert_eq!(
                validate_namespace(bad),
                Err(CredentialStoreError::NamespaceInvalid {
                    reason: "contains a dot"
                }),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn constants() {
        assert_eq!(DEFAULT_NAMESPACE, "");
        assert_eq!(NAMESPACE_SEPARATOR, '.');
        assert_eq!(MAX_KEY_BYTES, 1024);
        assert_eq!(MAX_NAMESPACE_BYTES, 256);
    }

    #[test]
    fn namespace_error_does_not_echo_the_namespace() {
        let namespace = format!("secret-ish{}", "n".repeat(MAX_NAMESPACE_BYTES));
        let error = validate_namespace(&namespace).unwrap_err();
        assert!(!error.to_string().contains("secret-ish"));
        assert!(!format!("{error:?}").contains("secret-ish"));
    }
}

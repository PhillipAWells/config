//! Coded, value-free error types of the credential store.
//!
//! Messages and `Debug` carry operation names, fixed reasons, keys,
//! namespaces and backend code strings only. They never contain a credential
//! value, and no variant has a `source`: a provider reduces a backend error to
//! a code and drops it, because backend errors can echo rejected content.
//!
//! Message style: a capitalised sentence that ends with a full stop. A key,
//! prefix or namespace in a message is written as an escaped, quoted string
//! (`{:?}`), cut to [`MAX_KEY_BYTES`] bytes before escaping, so a key with
//! control characters or newlines cannot forge log lines and an overlong key
//! cannot inflate the message. The fields themselves keep the text as given.

use core::fmt;

use thiserror::Error;

use crate::credentials::key::{DEFAULT_NAMESPACE, MAX_KEY_BYTES};

/// Error returned by every fallible public operation of the credential store.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::{CredentialErrorCode, CredentialStoreError};
///
/// let error = CredentialStoreError::NotFound { key: "api".to_owned() };
/// assert_eq!(error.code(), CredentialErrorCode::NotFound);
/// assert_eq!(error.to_string(), "Credential key \"api\" not found.");
/// ```
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CredentialStoreError {
    /// No credential is stored under the key (or the key is invalid, for `get`).
    ///
    /// The message shows the key escaped and cut to [`MAX_KEY_BYTES`] bytes.
    #[error("Credential key {} not found.", shown(.key))]
    NotFound {
        /// The requested key.
        key: String,
    },
    /// The key failed [`validate_key`](crate::credentials::validate_key).
    #[error("Invalid credential key: {reason}.")]
    InvalidKey {
        /// Fixed reason text: `"empty"`, `"too long"` or `"contains NUL"`.
        reason: &'static str,
    },
    /// The namespace failed [`validate_namespace`](crate::credentials::validate_namespace).
    #[error("Invalid credential namespace: {reason}.")]
    NamespaceInvalid {
        /// Fixed reason text: `"empty"`, `"too long"` or `"contains a dot"`.
        reason: &'static str,
    },
    /// No provider is registered for the namespace.
    #[error(
        "No credential provider is registered for namespace {}.",
        namespace_label(.namespace)
    )]
    ProviderNotRegistered {
        /// The namespace; the empty string is the default namespace.
        namespace: String,
    },
    /// A provider is already registered for the namespace.
    #[error(
        "A credential provider is already registered for namespace {}.",
        namespace_label(.namespace)
    )]
    ProviderAlreadyRegistered {
        /// The namespace; the empty string is the default namespace.
        namespace: String,
    },
    /// A wrapped provider returned a key outside the namespace.
    ///
    /// The message shows both strings escaped and cut to [`MAX_KEY_BYTES`]
    /// bytes.
    #[error(
        "Credential key {} does not start with prefix {}.",
        shown(.qualified_key),
        shown(.expected_prefix)
    )]
    KeyPrefixMismatch {
        /// The prefix every returned key was expected to start with.
        expected_prefix: String,
        /// The offending key as returned by the wrapped provider.
        qualified_key: String,
    },
    /// The backend operation failed.
    #[error(
        "Credential store operation \"{operation}\" failed{}.",
        backend_suffix(.backend_code)
    )]
    StoreFailure {
        /// Name of the failing provider operation.
        operation: &'static str,
        /// Fixed code string of the backend, if any.
        backend_code: Option<&'static str>,
    },
    /// A conditional set found a stored value other than the expected one, or
    /// no value at all. Nothing was written.
    #[error("Credential conditional set conflicted with the stored value.")]
    ConditionalSetConflict,
    /// The provider has no conditional write.
    #[error("Credential provider does not support a conditional set.")]
    ConditionalSetNotSupported,
    /// A bounded write loop ran out of attempts.
    #[error("Credential set gave up after {attempts} contended attempts.")]
    SetContention {
        /// The number of attempts made.
        attempts: usize,
    },
    /// The key is reserved: the encrypting decorator refuses every
    /// operation on a name under a key-holding prefix (the key ring's
    /// `pw-encryption-key.` or a configured one), so a master key stored in
    /// the wrapped provider is never served, overwritten or deleted through
    /// it. The message shows the key, never a value.
    #[error("Credential key {} is reserved for encryption keys.", shown(.key))]
    ReservedKey {
        /// The refused key.
        key: String,
    },
    /// A cipher operation failed; see [`CipherError`] for the reason.
    #[error("Credential cipher failure: {error}")]
    Cipher {
        /// The value-free cipher failure.
        error: CipherError,
    },
}

fn namespace_label(namespace: &str) -> String {
    if namespace == DEFAULT_NAMESPACE {
        "(default)".to_owned()
    } else {
        shown(namespace)
    }
}

/// `text` as an escaped, quoted string, cut to [`MAX_KEY_BYTES`] bytes (at a
/// character boundary) before escaping; a cut text has `...` after the
/// closing quote.
fn shown(text: &str) -> String {
    let mut end = text.len().min(MAX_KEY_BYTES);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    let head = text.get(..end).unwrap_or_default();
    if end < text.len() {
        format!("{head:?}...")
    } else {
        format!("{head:?}")
    }
}

fn backend_suffix(code: &Option<&'static str>) -> String {
    code.map_or_else(String::new, |code| format!(" ({code})"))
}

impl CredentialStoreError {
    /// The machine-readable code of this error.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::{CredentialErrorCode, CredentialStoreError};
    ///
    /// let error = CredentialStoreError::SetContention { attempts: 3 };
    /// assert_eq!(error.code(), CredentialErrorCode::SetContention);
    /// ```
    #[must_use]
    pub const fn code(&self) -> CredentialErrorCode {
        match self {
            Self::NotFound { .. } => CredentialErrorCode::NotFound,
            Self::InvalidKey { .. } => CredentialErrorCode::InvalidKey,
            Self::NamespaceInvalid { .. } => CredentialErrorCode::NamespaceInvalid,
            Self::ProviderNotRegistered { .. } => CredentialErrorCode::ProviderNotRegistered,
            Self::ProviderAlreadyRegistered { .. } => {
                CredentialErrorCode::ProviderAlreadyRegistered
            }
            Self::KeyPrefixMismatch { .. } => CredentialErrorCode::KeyPrefixMismatch,
            Self::StoreFailure { .. } => CredentialErrorCode::StoreFailure,
            Self::ConditionalSetConflict => CredentialErrorCode::ConditionalSetConflict,
            Self::ConditionalSetNotSupported => CredentialErrorCode::ConditionalSetNotSupported,
            Self::SetContention { .. } => CredentialErrorCode::SetContention,
            Self::ReservedKey { .. } => CredentialErrorCode::ReservedKey,
            Self::Cipher { .. } => CredentialErrorCode::Cipher,
        }
    }
}

/// A value-free failure of the encryption layer.
///
/// The type is always compiled, with or without the `encryption` feature, so
/// the public error surface does not change with features. Messages are fixed
/// text; only a key id (a label, never a secret) is ever echoed. No variant
/// carries a value, key bytes, a blob, a salt, a nonce or associated data,
/// and none has a `source`.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::CipherError;
///
/// assert_eq!(CipherError::DecryptionFailed.code(), "CIPHER_DECRYPTION_FAILED");
/// assert_eq!(CipherError::TooLarge.to_string(), "Secret value is too large to encrypt.");
/// ```
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CipherError {
    /// The stored text is not a well-formed encrypted blob.
    #[error("Encrypted value is malformed.")]
    Malformed,
    /// The blob carries a format version this build does not know.
    #[error("Encrypted value has an unsupported format version.")]
    UnsupportedVersion,
    /// The blob names a key id that is not loaded in the key ring.
    #[error("Encryption key id \"{key_id}\" is not loaded.")]
    UnknownKeyId {
        /// The key id named by the blob (a label, not a secret).
        key_id: String,
    },
    /// Authentication failed: wrong key, tampered bytes or wrong context.
    #[error("Encrypted value could not be decrypted.")]
    DecryptionFailed,
    /// The cipher failed to encrypt.
    #[error("Secret value could not be encrypted.")]
    EncryptionFailed,
    /// The value exceeds the size limit.
    #[error("Secret value is too large to encrypt.")]
    TooLarge,
    /// A stored value was not encrypted and the legacy policy rejects it.
    #[error("Stored value is not encrypted and plaintext is rejected.")]
    PlaintextRejected,
    /// The key ring specification or key material is invalid.
    #[error("Invalid encryption key ring: {reason}.")]
    InvalidKeyRing {
        /// Fixed reason text.
        reason: &'static str,
    },
    /// A padding bucket is not a power of two from 16 to 65536.
    #[error("Invalid padding bucket: must be a power of two from 16 to 65536.")]
    InvalidPadding,
    /// A custom context domain is not 1 to 32 characters of `[a-z0-9._-]`.
    #[error("Invalid cipher context domain.")]
    InvalidContext,
}

impl CipherError {
    /// The stable code string of this error.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CipherError;
    ///
    /// assert_eq!(CipherError::Malformed.code(), "CIPHER_MALFORMED");
    /// ```
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Malformed => "CIPHER_MALFORMED",
            Self::UnsupportedVersion => "CIPHER_UNSUPPORTED_VERSION",
            Self::UnknownKeyId { .. } => "CIPHER_UNKNOWN_KEY_ID",
            Self::DecryptionFailed => "CIPHER_DECRYPTION_FAILED",
            Self::EncryptionFailed => "CIPHER_ENCRYPTION_FAILED",
            Self::TooLarge => "CIPHER_TOO_LARGE",
            Self::PlaintextRejected => "CIPHER_PLAINTEXT_REJECTED",
            Self::InvalidKeyRing { .. } => "CIPHER_INVALID_KEY_RING",
            Self::InvalidPadding => "CIPHER_INVALID_PADDING",
            Self::InvalidContext => "CIPHER_INVALID_CONTEXT",
        }
    }
}

/// The machine-readable code of a [`CredentialStoreError`].
///
/// [`as_str`](Self::as_str) yields stable identifiers that logs and metrics can
/// rely on.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::CredentialErrorCode;
///
/// assert_eq!(CredentialErrorCode::NotFound.as_str(), "CREDENTIAL_NOT_FOUND");
/// assert_eq!(CredentialErrorCode::StoreFailure.to_string(), "STORE_FAILURE");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum CredentialErrorCode {
    /// `CREDENTIAL_NOT_FOUND`.
    NotFound,
    /// `INVALID_KEY`.
    InvalidKey,
    /// `CREDENTIAL_NAMESPACE_INVALID`.
    NamespaceInvalid,
    /// `CREDENTIAL_PROVIDER_NOT_REGISTERED`.
    ProviderNotRegistered,
    /// `CREDENTIAL_PROVIDER_ALREADY_REGISTERED`.
    ProviderAlreadyRegistered,
    /// `CREDENTIAL_KEY_PREFIX_MISMATCH`.
    KeyPrefixMismatch,
    /// `STORE_FAILURE`.
    StoreFailure,
    /// `CONDITIONAL_SET_CONFLICT`.
    ConditionalSetConflict,
    /// `CONDITIONAL_SET_NOT_SUPPORTED`.
    ConditionalSetNotSupported,
    /// `SET_CONTENTION`.
    SetContention,
    /// `CREDENTIAL_KEY_RESERVED`.
    ReservedKey,
    /// `CREDENTIAL_CIPHER_FAILURE`.
    Cipher,
}

impl CredentialErrorCode {
    /// Every code, in a fixed order; [`CredentialErrorCode::index`] is the position.
    pub const ALL: [Self; 12] = [
        Self::NotFound,
        Self::InvalidKey,
        Self::NamespaceInvalid,
        Self::ProviderNotRegistered,
        Self::ProviderAlreadyRegistered,
        Self::KeyPrefixMismatch,
        Self::StoreFailure,
        Self::ConditionalSetConflict,
        Self::ConditionalSetNotSupported,
        Self::SetContention,
        Self::ReservedKey,
        Self::Cipher,
    ];

    /// The position of this code in [`CredentialErrorCode::ALL`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialErrorCode;
    ///
    /// assert_eq!(CredentialErrorCode::NotFound.index(), 0);
    /// ```
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::NotFound => 0,
            Self::InvalidKey => 1,
            Self::NamespaceInvalid => 2,
            Self::ProviderNotRegistered => 3,
            Self::ProviderAlreadyRegistered => 4,
            Self::KeyPrefixMismatch => 5,
            Self::StoreFailure => 6,
            Self::ConditionalSetConflict => 7,
            Self::ConditionalSetNotSupported => 8,
            Self::SetContention => 9,
            Self::ReservedKey => 10,
            Self::Cipher => 11,
        }
    }

    /// The stable code string.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialErrorCode;
    ///
    /// assert_eq!(CredentialErrorCode::InvalidKey.as_str(), "INVALID_KEY");
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "CREDENTIAL_NOT_FOUND",
            Self::InvalidKey => "INVALID_KEY",
            Self::NamespaceInvalid => "CREDENTIAL_NAMESPACE_INVALID",
            Self::ProviderNotRegistered => "CREDENTIAL_PROVIDER_NOT_REGISTERED",
            Self::ProviderAlreadyRegistered => "CREDENTIAL_PROVIDER_ALREADY_REGISTERED",
            Self::KeyPrefixMismatch => "CREDENTIAL_KEY_PREFIX_MISMATCH",
            Self::StoreFailure => "STORE_FAILURE",
            Self::ConditionalSetConflict => "CONDITIONAL_SET_CONFLICT",
            Self::ConditionalSetNotSupported => "CONDITIONAL_SET_NOT_SUPPORTED",
            Self::SetContention => "SET_CONTENTION",
            Self::ReservedKey => "CREDENTIAL_KEY_RESERVED",
            Self::Cipher => "CREDENTIAL_CIPHER_FAILURE",
        }
    }
}

impl fmt::Display for CredentialErrorCode {
    /// Writes [`CredentialErrorCode::as_str`].
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::CredentialErrorCode;
    ///
    /// assert_eq!(CredentialErrorCode::SetContention.to_string(), "SET_CONTENTION");
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::secret::SecretString;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

    fn sample() -> Vec<(
        CredentialStoreError,
        CredentialErrorCode,
        &'static str,
        &'static str,
    )> {
        vec![
            (
                CredentialStoreError::NotFound { key: "api".into() },
                CredentialErrorCode::NotFound,
                "CREDENTIAL_NOT_FOUND",
                "Credential key \"api\" not found.",
            ),
            (
                CredentialStoreError::InvalidKey { reason: "empty" },
                CredentialErrorCode::InvalidKey,
                "INVALID_KEY",
                "Invalid credential key: empty.",
            ),
            (
                CredentialStoreError::NamespaceInvalid {
                    reason: "contains a dot",
                },
                CredentialErrorCode::NamespaceInvalid,
                "CREDENTIAL_NAMESPACE_INVALID",
                "Invalid credential namespace: contains a dot.",
            ),
            (
                CredentialStoreError::ProviderNotRegistered {
                    namespace: "prod".into(),
                },
                CredentialErrorCode::ProviderNotRegistered,
                "CREDENTIAL_PROVIDER_NOT_REGISTERED",
                "No credential provider is registered for namespace \"prod\".",
            ),
            (
                CredentialStoreError::ProviderNotRegistered {
                    namespace: String::new(),
                },
                CredentialErrorCode::ProviderNotRegistered,
                "CREDENTIAL_PROVIDER_NOT_REGISTERED",
                "No credential provider is registered for namespace (default).",
            ),
            (
                CredentialStoreError::ProviderAlreadyRegistered {
                    namespace: String::new(),
                },
                CredentialErrorCode::ProviderAlreadyRegistered,
                "CREDENTIAL_PROVIDER_ALREADY_REGISTERED",
                "A credential provider is already registered for namespace (default).",
            ),
            (
                CredentialStoreError::ProviderAlreadyRegistered {
                    namespace: "prod".into(),
                },
                CredentialErrorCode::ProviderAlreadyRegistered,
                "CREDENTIAL_PROVIDER_ALREADY_REGISTERED",
                "A credential provider is already registered for namespace \"prod\".",
            ),
            (
                CredentialStoreError::KeyPrefixMismatch {
                    expected_prefix: "a.".into(),
                    qualified_key: "b.x".into(),
                },
                CredentialErrorCode::KeyPrefixMismatch,
                "CREDENTIAL_KEY_PREFIX_MISMATCH",
                "Credential key \"b.x\" does not start with prefix \"a.\".",
            ),
            (
                CredentialStoreError::StoreFailure {
                    operation: "get",
                    backend_code: None,
                },
                CredentialErrorCode::StoreFailure,
                "STORE_FAILURE",
                "Credential store operation \"get\" failed.",
            ),
            (
                CredentialStoreError::StoreFailure {
                    operation: "set",
                    backend_code: Some("TIMEOUT"),
                },
                CredentialErrorCode::StoreFailure,
                "STORE_FAILURE",
                "Credential store operation \"set\" failed (TIMEOUT).",
            ),
            (
                CredentialStoreError::ConditionalSetConflict,
                CredentialErrorCode::ConditionalSetConflict,
                "CONDITIONAL_SET_CONFLICT",
                "Credential conditional set conflicted with the stored value.",
            ),
            (
                CredentialStoreError::ConditionalSetNotSupported,
                CredentialErrorCode::ConditionalSetNotSupported,
                "CONDITIONAL_SET_NOT_SUPPORTED",
                "Credential provider does not support a conditional set.",
            ),
            (
                CredentialStoreError::SetContention { attempts: 5 },
                CredentialErrorCode::SetContention,
                "SET_CONTENTION",
                "Credential set gave up after 5 contended attempts.",
            ),
            (
                CredentialStoreError::ReservedKey {
                    key: "pw-encryption-key.k1".into(),
                },
                CredentialErrorCode::ReservedKey,
                "CREDENTIAL_KEY_RESERVED",
                "Credential key \"pw-encryption-key.k1\" is reserved for encryption keys.",
            ),
            (
                CredentialStoreError::Cipher {
                    error: CipherError::DecryptionFailed,
                },
                CredentialErrorCode::Cipher,
                "CREDENTIAL_CIPHER_FAILURE",
                "Credential cipher failure: Encrypted value could not be decrypted.",
            ),
        ]
    }

    #[test]
    fn codes_and_messages_match_the_table() {
        for (error, code, text, message) in sample() {
            assert_eq!(error.code(), code);
            assert_eq!(code.as_str(), text);
            assert_eq!(code.to_string(), text);
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn keys_in_messages_are_escaped_and_bounded() {
        let forged = CredentialStoreError::NotFound {
            key: "a\nERROR forged\r\u{1b}[31m\"".into(),
        };
        assert_eq!(
            forged.to_string(),
            r#"Credential key "a\nERROR forged\r\u{1b}[31m\"" not found."#
        );

        let long = "é".repeat(MAX_KEY_BYTES);
        let shown = CredentialStoreError::NotFound { key: long }.to_string();
        let head = "é".repeat(MAX_KEY_BYTES / 2);
        assert_eq!(shown, format!("Credential key \"{head}\"... not found."));

        let mismatch = CredentialStoreError::KeyPrefixMismatch {
            expected_prefix: "a.".into(),
            qualified_key: format!("b\n{}", "x".repeat(5000)),
        }
        .to_string();
        assert!(!mismatch.contains('\n'));
        assert!(mismatch.len() < MAX_KEY_BYTES + 100, "{}", mismatch.len());

        let namespace = CredentialStoreError::ProviderNotRegistered {
            namespace: "p\nq".into(),
        };
        assert_eq!(
            namespace.to_string(),
            r#"No credential provider is registered for namespace "p\nq"."#
        );
    }

    #[test]
    fn errors_have_no_source() {
        for (error, ..) in sample() {
            assert!(std::error::Error::source(&error).is_none());
        }
    }

    #[test]
    fn no_error_output_contains_a_secret_value() {
        let secret = SecretString::new(SENTINEL);
        // Errors never take a value, so provoked errors cannot contain it.
        for (error, ..) in sample() {
            assert!(!error.to_string().contains(SENTINEL));
            assert!(!format!("{error:?}").contains(SENTINEL));
            assert!(!format!("{error:#?}").contains(SENTINEL));
        }
        assert!(!format!("{secret:?}").contains(SENTINEL));
    }

    fn cipher_samples() -> Vec<(CipherError, &'static str, &'static str)> {
        vec![
            (
                CipherError::Malformed,
                "CIPHER_MALFORMED",
                "Encrypted value is malformed.",
            ),
            (
                CipherError::UnsupportedVersion,
                "CIPHER_UNSUPPORTED_VERSION",
                "Encrypted value has an unsupported format version.",
            ),
            (
                CipherError::UnknownKeyId {
                    key_id: "k1".into(),
                },
                "CIPHER_UNKNOWN_KEY_ID",
                "Encryption key id \"k1\" is not loaded.",
            ),
            (
                CipherError::DecryptionFailed,
                "CIPHER_DECRYPTION_FAILED",
                "Encrypted value could not be decrypted.",
            ),
            (
                CipherError::EncryptionFailed,
                "CIPHER_ENCRYPTION_FAILED",
                "Secret value could not be encrypted.",
            ),
            (
                CipherError::TooLarge,
                "CIPHER_TOO_LARGE",
                "Secret value is too large to encrypt.",
            ),
            (
                CipherError::PlaintextRejected,
                "CIPHER_PLAINTEXT_REJECTED",
                "Stored value is not encrypted and plaintext is rejected.",
            ),
            (
                CipherError::InvalidKeyRing {
                    reason: "duplicate",
                },
                "CIPHER_INVALID_KEY_RING",
                "Invalid encryption key ring: duplicate.",
            ),
            (
                CipherError::InvalidPadding,
                "CIPHER_INVALID_PADDING",
                "Invalid padding bucket: must be a power of two from 16 to 65536.",
            ),
            (
                CipherError::InvalidContext,
                "CIPHER_INVALID_CONTEXT",
                "Invalid cipher context domain.",
            ),
        ]
    }

    #[test]
    fn cipher_codes_and_messages_match_the_table() {
        for (error, code, message) in cipher_samples() {
            assert_eq!(error.code(), code);
            assert_eq!(error.to_string(), message);
            assert!(std::error::Error::source(&error).is_none());
            let wrapped = CredentialStoreError::Cipher { error };
            assert_eq!(wrapped.code(), CredentialErrorCode::Cipher);
            assert_eq!(
                wrapped.to_string(),
                format!("Credential cipher failure: {message}")
            );
            assert!(std::error::Error::source(&wrapped).is_none());
        }
    }

    #[test]
    fn cipher_errors_carry_no_sentinel() {
        // The only constructor inputs are a key id label and a fixed reason;
        // every other variant has no field, so a sentinel cannot enter it.
        // The key id is echoed verbatim and nothing else is added to it.
        let echoed = CipherError::UnknownKeyId {
            key_id: SENTINEL.into(),
        };
        assert_eq!(
            echoed.to_string(),
            format!("Encryption key id \"{SENTINEL}\" is not loaded.")
        );
        for (error, ..) in cipher_samples() {
            let wrapped = CredentialStoreError::Cipher {
                error: error.clone(),
            };
            for text in [
                error.to_string(),
                format!("{error:?}"),
                format!("{error:#?}"),
                wrapped.to_string(),
                format!("{wrapped:?}"),
                format!("{wrapped:#?}"),
            ] {
                assert!(!text.contains(SENTINEL));
            }
        }
    }

    #[test]
    fn is_send_sync_and_clonable() {
        fn assert_cipher<T: Send + Sync + Clone>() {}
        assert_cipher::<CipherError>();
        fn assert_send_sync<T: Send + Sync + Clone>() {}
        assert_send_sync::<CredentialStoreError>();
        assert_send_sync::<CredentialErrorCode>();
    }
}

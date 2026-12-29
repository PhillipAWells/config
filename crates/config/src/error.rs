//! Configuration error types.
//!
//! No error in this module ever carries a configuration value. Errors carry
//! key names, provider names and (for files) paths. An [`std::io::Error`] is
//! reduced to its [`std::io::ErrorKind`] and a parser error to a line and
//! column, so no error has a `source` that could embed a value.

use std::io::ErrorKind;
use std::path::PathBuf;

use thiserror::Error;

use crate::value::ValueError;

/// Error returned by every fallible public operation of the configuration layer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// A descriptor, namespace or key identity conflicts with an existing registration.
    ///
    /// The name is shown in escaped (`Debug`) form so control characters stay visible.
    #[error("Conflicting registration for configuration key: {key:?}")]
    Registration {
        /// Name of the conflicting key.
        key: String,
    },
    /// The key has not been registered with the manager.
    #[error("Configuration key is not registered: {key}")]
    NotRegistered {
        /// Name of the unregistered key.
        key: String,
    },
    /// The key is registered but has no value in the requested tier.
    #[error("Configuration key is not set: {key}")]
    NotSet {
        /// Name of the key without a value.
        key: String,
    },
    /// A required value is unset, null or empty.
    #[error("Missing required configuration value: {key}")]
    Required {
        /// Name of the missing key.
        key: String,
    },
    /// A value failed conversion or validation. The value itself is never included.
    #[error("Validation failed for configuration key {key}: {kind}")]
    Validation {
        /// Name of the key whose value failed.
        key: String,
        /// Why the value failed.
        kind: ValidationKind,
    },
    /// Strict mode: a provider value for the key was rejected. The value is never included.
    #[error("Provider {provider} supplied an invalid value for configuration key {key}: {kind}")]
    ProviderValue {
        /// Name of the key whose provider value was rejected.
        key: String,
        /// Name of the provider that supplied it.
        provider: String,
        /// Why the value was rejected.
        kind: ValidationKind,
    },
    /// A key name is not acceptable (empty, or containing `=`, whitespace, control characters or `#`).
    ///
    /// The name is shown in escaped (`Debug`) form so control characters stay visible.
    #[error("Invalid configuration key name: {key:?}")]
    InvalidKey {
        /// The rejected name.
        key: String,
    },
    /// A provider failed while loading or saving.
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

impl ConfigError {
    /// Every value [`ConfigError::kind`] returns, in a fixed order.
    pub const KINDS: [&'static str; 8] = [
        "registration",
        "not_registered",
        "not_set",
        "required",
        "validation",
        "provider_value",
        "invalid_key",
        "provider",
    ];

    /// A closed, value-free name of the variant, one of [`ConfigError::KINDS`].
    ///
    /// Safe to use as a metric label: it never carries a key, provider or value.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::error::ConfigError;
    ///
    /// let err = ConfigError::NotSet { key: "PORT".to_owned() };
    /// assert_eq!(err.kind(), "not_set");
    /// assert!(ConfigError::KINDS.contains(&err.kind()));
    /// ```
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Registration { .. } => "registration",
            Self::NotRegistered { .. } => "not_registered",
            Self::NotSet { .. } => "not_set",
            Self::Required { .. } => "required",
            Self::Validation { .. } => "validation",
            Self::ProviderValue { .. } => "provider_value",
            Self::InvalidKey { .. } => "invalid_key",
            Self::Provider(_) => "provider",
        }
    }
}

/// Why a configuration value failed validation. Never carries the value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ValidationKind {
    /// The value has a different type than the key expects.
    #[error("expected {expected}, found {found}")]
    TypeMismatch {
        /// Type name the key expects.
        expected: &'static str,
        /// Type name that was found.
        found: &'static str,
    },
    /// A number does not fit the target type.
    #[error("value out of range")]
    OutOfRange,
    /// A floating point value is not finite.
    #[error("value is not finite")]
    NonFinite,
    /// A validator rejected the value.
    ///
    /// The message is the validator's own and is present only for non-secret
    /// keys; for a secret key it is `None`.
    #[error("{}", display_rejected(.0.as_deref()))]
    Rejected(Option<String>),
}

impl ValidationKind {
    /// Maps a value-free conversion failure to its validation kind.
    pub(crate) fn from_value_error(err: ValueError) -> Self {
        match err {
            ValueError::TypeMismatch { expected, found } => Self::TypeMismatch { expected, found },
            ValueError::OutOfRange { .. } => Self::OutOfRange,
            ValueError::NonFinite => Self::NonFinite,
        }
    }

    /// Builds a [`ValidationKind::Rejected`], dropping the message when the key is secret.
    #[must_use]
    pub fn rejected(message: String, secret: bool) -> Self {
        if secret {
            Self::Rejected(None)
        } else {
            Self::Rejected(Some(message))
        }
    }
}

fn display_rejected(message: Option<&str>) -> String {
    match message {
        Some(text) => format!("rejected: {text}"),
        None => "rejected".to_owned(),
    }
}

/// Error returned by a configuration provider.
///
/// External provider crates may construct every variant.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ProviderError {
    /// An I/O operation failed. Only the error kind is kept.
    #[error("I/O error ({kind}) for path: {}", path.display())]
    Io {
        /// Path that was being accessed (or a storage key for non-file media).
        path: PathBuf,
        /// Kind of the underlying I/O error.
        kind: ErrorKind,
    },
    /// A non-file backend (a credential store, a database) failed. Carries an
    /// opaque source identifier and the [`ErrorKind`], never a value, key
    /// text from the backend or a path.
    #[error("Backend error ({kind}) for source: {source_id:?}")]
    Backend {
        /// Identifier of the backend instance, for example the credential key
        /// a provider stores its entries under. Never a secret.
        source_id: String,
        /// Kind of the failure.
        kind: ErrorKind,
    },
    /// A provider name is not acceptable (empty or whitespace-only). The name
    /// is not carried.
    #[error("Invalid provider name")]
    InvalidProviderName,
    /// A path was empty or contained a `..` component.
    #[error("Path traversal rejected: {}", path.display())]
    PathTraversal {
        /// The rejected path.
        path: PathBuf,
    },
    /// The final path component is a symbolic link.
    #[error("Symbolic link rejected: {}", path.display())]
    SymlinkRejected {
        /// The rejected path.
        path: PathBuf,
    },
    /// A file exceeds the read size limit.
    #[error("File exceeds the {limit} byte limit: {}", path.display())]
    FileTooLarge {
        /// Path of the oversized file.
        path: PathBuf,
        /// Limit in bytes.
        limit: u64,
    },
    /// A required file does not exist.
    #[error("Required file not found: {}", path.display())]
    NotFound {
        /// Path of the missing file.
        path: PathBuf,
    },
    /// File content is not valid syntax. Only the position is kept, never source text.
    #[error("Parse error at line {line}, column {column}")]
    Parse {
        /// One-based line of the error.
        line: usize,
        /// One-based column of the error.
        column: usize,
    },
    /// Two keys collide after flattening or sectioning.
    ///
    /// The name is shown in escaped (`Debug`) form so control characters stay visible.
    #[error("Key collision: {key:?}")]
    KeyCollision {
        /// Name of the colliding key.
        key: String,
    },
    /// A key name cannot be represented by the provider.
    #[error("Invalid key for provider: {key:?}")]
    InvalidKey {
        /// The rejected name.
        key: String,
    },
    /// A value cannot be represented by the provider (for example a line
    /// break in a `.env` value). Carries the key name only, never the value.
    #[error("Value of key {key:?} cannot be represented by the provider")]
    InvalidValue {
        /// Name of the key whose value was rejected.
        key: String,
    },
    /// A file mode has bits outside the POSIX permission bits (`0o7777`).
    #[error("Invalid file mode {mode:#o}: only the bits of 0o7777 are allowed")]
    InvalidFileMode {
        /// The rejected mode.
        mode: u32,
    },
    /// A value could not be serialized.
    #[error("Failed to serialize configuration")]
    Serialization,
    /// A stored secret value could not be decrypted. Carries no key, value or
    /// ciphertext.
    #[error("Failed to decrypt configuration value")]
    Decryption,
    /// A secret file named by a `NAME<suffix>` variable could not be used.
    ///
    /// Carries the variable name and an [`ErrorKind`] only, never the
    /// pointer value (a misconfigured pointer may hold the secret itself),
    /// file content or the plain variable's value. The kind is the `io` kind
    /// for I/O failures, `InvalidInput` for a rejected path (empty or `..`),
    /// `PermissionDenied` for a symbolic link or a pointer outside the secret
    /// directory, `NotFound` for a missing file, `InvalidData` for an
    /// oversize file or content that is not UTF-8, and `Unsupported` on
    /// `wasm32`, where files cannot be read.
    #[error("Secret file for variable {variable} unusable ({kind})")]
    SecretFile {
        /// Name of the pointer variable, for example `DB_PASSWORD_FILE`.
        variable: String,
        /// Why the file could not be used.
        kind: ErrorKind,
    },
    /// The provider is not available on this platform.
    #[error("Provider is not supported on this platform: {provider}")]
    Unsupported {
        /// Name of the unsupported provider.
        provider: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTINEL: &str = "s3cr3t-sentinel-value";

    fn assert_send_sync_static<T: Send + Sync + 'static>() {}

    #[test]
    fn errors_are_send_sync_static() {
        assert_send_sync_static::<ConfigError>();
        assert_send_sync_static::<ValidationKind>();
        assert_send_sync_static::<ProviderError>();
    }

    #[test]
    fn config_error_display() {
        let key = || "APP_KEY".to_owned();
        assert_eq!(
            ConfigError::Registration { key: key() }.to_string(),
            "Conflicting registration for configuration key: \"APP_KEY\""
        );
        assert_eq!(
            ConfigError::Registration {
                key: "A\nB".to_owned()
            }
            .to_string(),
            "Conflicting registration for configuration key: \"A\\nB\""
        );
        assert_eq!(
            ConfigError::NotRegistered { key: key() }.to_string(),
            "Configuration key is not registered: APP_KEY"
        );
        assert_eq!(
            ConfigError::NotSet { key: key() }.to_string(),
            "Configuration key is not set: APP_KEY"
        );
        assert_eq!(
            ConfigError::Required { key: key() }.to_string(),
            "Missing required configuration value: APP_KEY"
        );
        assert_eq!(
            ConfigError::Validation {
                key: key(),
                kind: ValidationKind::OutOfRange
            }
            .to_string(),
            "Validation failed for configuration key APP_KEY: value out of range"
        );
        assert_eq!(
            ConfigError::InvalidKey {
                key: "A B".to_owned()
            }
            .to_string(),
            "Invalid configuration key name: \"A B\""
        );
        assert_eq!(
            ConfigError::InvalidKey {
                key: "A\nB".to_owned()
            }
            .to_string(),
            "Invalid configuration key name: \"A\\nB\""
        );
        assert_eq!(
            ConfigError::Provider(ProviderError::Serialization).to_string(),
            "Failed to serialize configuration"
        );
    }

    #[test]
    fn value_errors_map_to_validation_kinds() {
        assert_eq!(
            ValidationKind::from_value_error(ValueError::TypeMismatch {
                expected: "bool",
                found: "int"
            }),
            ValidationKind::TypeMismatch {
                expected: "bool",
                found: "int"
            }
        );
        assert_eq!(
            ValidationKind::from_value_error(ValueError::OutOfRange { expected: "u16" }),
            ValidationKind::OutOfRange
        );
        assert_eq!(
            ValidationKind::from_value_error(ValueError::NonFinite),
            ValidationKind::NonFinite
        );
    }

    #[test]
    fn validation_kind_display() {
        assert_eq!(
            ValidationKind::TypeMismatch {
                expected: "bool",
                found: "string"
            }
            .to_string(),
            "expected bool, found string"
        );
        assert_eq!(ValidationKind::OutOfRange.to_string(), "value out of range");
        assert_eq!(ValidationKind::NonFinite.to_string(), "value is not finite");
        assert_eq!(
            ValidationKind::Rejected(Some("too short".to_owned())).to_string(),
            "rejected: too short"
        );
        assert_eq!(ValidationKind::Rejected(None).to_string(), "rejected");
    }

    #[test]
    fn provider_error_display() {
        assert_eq!(
            ProviderError::Io {
                path: PathBuf::from("a/b.env"),
                kind: ErrorKind::PermissionDenied
            }
            .to_string(),
            format!(
                "I/O error ({}) for path: a/b.env",
                ErrorKind::PermissionDenied
            )
        );
        assert_eq!(
            ProviderError::PathTraversal {
                path: PathBuf::from("../x")
            }
            .to_string(),
            "Path traversal rejected: ../x"
        );
        assert_eq!(
            ProviderError::SymlinkRejected {
                path: PathBuf::from("link")
            }
            .to_string(),
            "Symbolic link rejected: link"
        );
        assert_eq!(
            ProviderError::FileTooLarge {
                path: PathBuf::from("big"),
                limit: 10
            }
            .to_string(),
            "File exceeds the 10 byte limit: big"
        );
        assert_eq!(
            ProviderError::NotFound {
                path: PathBuf::from("missing.json")
            }
            .to_string(),
            "Required file not found: missing.json"
        );
        assert_eq!(
            ProviderError::Parse { line: 3, column: 7 }.to_string(),
            "Parse error at line 3, column 7"
        );
        assert_eq!(
            ProviderError::KeyCollision {
                key: "A_B".to_owned()
            }
            .to_string(),
            "Key collision: \"A_B\""
        );
        assert_eq!(
            ProviderError::KeyCollision {
                key: "A\u{1b}B".to_owned()
            }
            .to_string(),
            "Key collision: \"A\\u{1b}B\""
        );
        assert_eq!(
            ProviderError::InvalidValue {
                key: "A\nB".to_owned()
            }
            .to_string(),
            "Value of key \"A\\nB\" cannot be represented by the provider"
        );
        assert_eq!(
            ProviderError::InvalidFileMode { mode: 0o10600 }.to_string(),
            "Invalid file mode 0o10600: only the bits of 0o7777 are allowed"
        );
        assert_eq!(
            ProviderError::InvalidKey {
                key: "a=b".to_owned()
            }
            .to_string(),
            "Invalid key for provider: \"a=b\""
        );
        assert_eq!(
            ProviderError::Serialization.to_string(),
            "Failed to serialize configuration"
        );
        assert_eq!(
            ProviderError::Unsupported {
                provider: "web-storage"
            }
            .to_string(),
            "Provider is not supported on this platform: web-storage"
        );
        assert_eq!(
            ProviderError::Backend {
                source_id: "app".to_owned(),
                kind: ErrorKind::WouldBlock,
            }
            .to_string(),
            "Backend error (operation would block) for source: \"app\""
        );
        assert_eq!(
            ProviderError::InvalidProviderName.to_string(),
            "Invalid provider name"
        );
    }

    #[test]
    fn decryption_error_is_fixed_and_value_free() {
        let err = ProviderError::Decryption;
        assert_eq!(err.to_string(), "Failed to decrypt configuration value");
        assert!(!err.to_string().contains(SENTINEL));
        assert!(!format!("{err:?}").contains(SENTINEL));
        assert_eq!(format!("{err:?}"), "Decryption");
    }

    #[test]
    fn provider_error_converts_into_config_error() {
        let err: ConfigError = ProviderError::Parse { line: 1, column: 2 }.into();
        assert_eq!(
            err,
            ConfigError::Provider(ProviderError::Parse { line: 1, column: 2 })
        );
    }

    #[test]
    fn rejected_drops_message_for_secret_keys() {
        let kind = ValidationKind::rejected(SENTINEL.to_owned(), true);
        assert_eq!(kind, ValidationKind::Rejected(None));
        let err = ConfigError::Validation {
            key: "API_TOKEN".to_owned(),
            kind,
        };
        assert!(!err.to_string().contains(SENTINEL));
        assert!(!format!("{err:?}").contains(SENTINEL));
    }

    #[test]
    fn rejected_keeps_message_for_non_secret_keys() {
        let kind = ValidationKind::rejected("too short".to_owned(), false);
        assert_eq!(kind, ValidationKind::Rejected(Some("too short".to_owned())));
    }
}

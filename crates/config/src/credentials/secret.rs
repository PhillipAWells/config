//! `SecretString`, the value type of the credential store.
//!
//! The type never prints its content: `Debug` is redacting and there is no
//! `Display`, `Hash`, `Ord`, `Default` or `Serialize`. The only ways out are
//! [`SecretString::expose_secret`] and [`SecretString::into_exposed`]. The
//! buffer is wiped when the value is dropped. Copies made by [`Clone`], by the
//! allocator or by a caller are not covered.

use core::fmt;

/// A secret text value that never reveals its content through formatting.
///
/// The value is stored verbatim; the empty string is valid. `Debug` prints
/// `SecretString(<redacted>)` with neither the content nor the length.
///
/// The buffer is wiped on drop.
///
/// # Examples
///
/// ```
/// use pawells_config::credentials::SecretString;
///
/// let secret = SecretString::new("hunter2");
/// assert_eq!(secret.expose_secret(), "hunter2");
/// assert_eq!(format!("{secret:?}"), "SecretString(<redacted>)");
/// ```
#[derive(Clone)]
pub struct SecretString {
    value: String,
}

impl SecretString {
    /// Wraps a value verbatim.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// let secret = SecretString::new(String::from("token"));
    /// assert_eq!(secret.expose_secret(), "token");
    /// ```
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Borrows the secret content.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// assert_eq!(SecretString::new("a b").expose_secret(), "a b");
    /// ```
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.value
    }

    /// Consumes the wrapper and returns the secret content.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// assert_eq!(SecretString::new("abc").into_exposed(), "abc");
    /// ```
    #[must_use]
    pub fn into_exposed(mut self) -> String {
        core::mem::take(&mut self.value)
    }

    /// Whether the secret content is the empty string.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// assert!(SecretString::new("").is_empty());
    /// assert!(!SecretString::new("x").is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

impl Drop for SecretString {
    /// Wipes the buffer.
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.value);
    }
}

impl From<String> for SecretString {
    /// Wraps an owned string verbatim.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// let secret = SecretString::from(String::from("v"));
    /// assert_eq!(secret.expose_secret(), "v");
    /// ```
    fn from(value: String) -> Self {
        Self { value }
    }
}

impl From<&str> for SecretString {
    /// Copies a string slice verbatim.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// let secret = SecretString::from("v");
    /// assert_eq!(secret.expose_secret(), "v");
    /// ```
    fn from(value: &str) -> Self {
        Self {
            value: value.to_owned(),
        }
    }
}

impl PartialEq for SecretString {
    /// Compares every byte without an early exit, passing the accumulator
    /// through [`core::hint::black_box`] at each step so the optimiser has
    /// no reason to add one; the time is meant to depend on the lengths only.
    /// Best-effort timing hygiene, not a guaranteed constant-time comparison
    /// and not a security boundary.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// assert_eq!(SecretString::new("a"), SecretString::new("a"));
    /// assert_ne!(SecretString::new("a"), SecretString::new("b"));
    /// ```
    fn eq(&self, other: &Self) -> bool {
        let left = self.value.as_bytes();
        let right = other.value.as_bytes();
        if left.len() != right.len() {
            return false;
        }
        left.iter()
            .zip(right.iter())
            .fold(0_u8, |diff, (a, b)| core::hint::black_box(diff | (a ^ b)))
            == 0
    }
}

impl Eq for SecretString {}

impl fmt::Debug for SecretString {
    /// Always `SecretString(<redacted>)`, with neither content nor length.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::SecretString;
    ///
    /// assert_eq!(format!("{:?}", SecretString::new("")), "SecretString(<redacted>)");
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::SecretString;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn debug_is_redacted_without_content_or_length() {
        for value in [SENTINEL, "", "x"] {
            let secret = SecretString::new(value);
            assert_eq!(format!("{secret:?}"), "SecretString(<redacted>)");
            assert_eq!(format!("{secret:#?}"), "SecretString(<redacted>)");
        }
    }

    #[test]
    fn nested_debug_stays_value_free() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Holder {
            secret: SecretString,
        }
        let holder = Holder {
            secret: SecretString::new(SENTINEL),
        };
        assert!(!format!("{holder:?}").contains(SENTINEL));
        assert!(!format!("{holder:#?}").contains(SENTINEL));
    }

    #[test]
    fn value_is_stored_verbatim() {
        let padded = SecretString::new("  padded \n");
        assert_eq!(padded.expose_secret(), "  padded \n");
        assert!(SecretString::new("").is_empty());
        assert!(!padded.is_empty());
        assert_eq!(padded.into_exposed(), "  padded \n");
    }

    #[test]
    fn conversions_and_clone() {
        let from_str = SecretString::from("a");
        let from_string = SecretString::from(String::from("a"));
        assert_eq!(from_str, from_string);
        assert_eq!(from_str.clone(), from_str);
    }

    #[test]
    fn equality_compares_content() {
        assert_eq!(SecretString::new("abc"), SecretString::new("abc"));
        assert_ne!(SecretString::new("abc"), SecretString::new("abd"));
        assert_ne!(SecretString::new("abc"), SecretString::new("abcd"));
        assert_ne!(SecretString::new(""), SecretString::new("a"));
        assert_eq!(SecretString::new(""), SecretString::new(""));
    }

    #[test]
    fn into_exposed_returns_the_content_and_leaves_an_empty_value_to_drop() {
        let secret = SecretString::new(SENTINEL);
        assert_eq!(secret.into_exposed(), SENTINEL);
    }

    #[test]
    fn dropping_does_not_affect_clones() {
        let original = SecretString::new(SENTINEL);
        let copy = original.clone();
        drop(original);
        assert_eq!(copy.expose_secret(), SENTINEL);
    }

    #[test]
    fn implements_the_wipe_on_drop() {
        assert!(core::mem::needs_drop::<SecretString>());
        // The wipe itself cannot be observed without `unsafe`; the buffer
        // wiper is exercised on a live value instead.
        let mut text = String::from(SENTINEL);
        zeroize::Zeroize::zeroize(&mut text);
        assert!(text.is_empty());
    }

    #[test]
    fn is_send_and_sync() {
        assert_send_sync::<SecretString>();
    }
}

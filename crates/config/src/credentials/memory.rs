//! In-memory credential provider for tests and local development.
//!
//! Values live in process memory and vanish on exit. Keys are held in a
//! `BTreeMap`, whose order is the `list` contract order (ascending UTF-8 byte
//! order), so `list` is a range scan with no sort. Every future is already
//! complete when built, so it is ready on first poll.

use core::fmt;
use std::collections::BTreeMap;
use std::future::ready;
use std::ops::Bound;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::credentials::error::CredentialStoreError;
use crate::credentials::key::validate_key;
use crate::credentials::provider::{
    CredentialFuture, CredentialProvider, ListOptions, conditional_set_conflict,
};
use crate::credentials::secret::SecretString;

/// A [`CredentialProvider`] that keeps secrets in process memory.
///
/// The mutex is taken inside synchronous sections only and a poisoned lock is
/// recovered. `Debug` prints the entry count only, never keys or values.
///
/// # Examples
///
/// ```
/// use std::future::Future;
/// use std::pin::pin;
/// use std::task::{Context, Poll, Waker};
///
/// use pawells_config::credentials::MemoryCredentialProvider;
/// use pawells_config::credentials::CredentialProvider;
/// use pawells_config::credentials::SecretString;
///
/// let provider = MemoryCredentialProvider::new();
/// let value = SecretString::new("hunter2");
/// let mut cx = Context::from_waker(Waker::noop());
///
/// let mut set = pin!(provider.set("api", &value));
/// assert!(matches!(set.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
///
/// let mut get = pin!(provider.get("api"));
/// match get.as_mut().poll(&mut cx) {
///     Poll::Ready(Ok(found)) => assert_eq!(found.expose_secret(), "hunter2"),
///     _ => panic!("expected a ready value"),
/// }
/// ```
#[derive(Default)]
pub struct MemoryCredentialProvider {
    entries: Mutex<BTreeMap<String, SecretString>>,
}

impl MemoryCredentialProvider {
    /// Creates an empty provider.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::MemoryCredentialProvider;
    ///
    /// assert!(MemoryCredentialProvider::new().is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of stored credentials.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::MemoryCredentialProvider;
    ///
    /// assert_eq!(MemoryCredentialProvider::new().len(), 0);
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no credential is stored.
    ///
    /// # Examples
    ///
    /// ```
    /// use pawells_config::credentials::MemoryCredentialProvider;
    ///
    /// assert!(MemoryCredentialProvider::new().is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, SecretString>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The page of `options`, as a range scan of the ordered map.
    ///
    /// The scan starts at the later of the prefix and the `start_after`
    /// cursor (exclusive), so a page by cursor costs O(log n + page); a
    /// `skip` is walked. The lock is held for the scan and the clone of the
    /// page, which is accepted for this test and development provider: a
    /// caller pages with the cursor and a bounded `limit` to keep the
    /// section short.
    fn list_keys(&self, options: &ListOptions) -> Vec<String> {
        let prefix = options.prefix.as_deref().unwrap_or("");
        let start = match options.start_after.as_deref() {
            Some(cursor) if cursor >= prefix => Bound::Excluded(cursor),
            _ => Bound::Included(prefix),
        };
        let entries = self.lock();
        entries
            .range::<str, _>((start, Bound::Unbounded))
            .map(|(key, _)| key)
            .take_while(|key| key.starts_with(prefix))
            .skip(options.skip)
            .take(options.limit.unwrap_or(usize::MAX))
            .cloned()
            .collect()
    }
}

impl fmt::Debug for MemoryCredentialProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryCredentialProvider")
            .field("entries", &self.len())
            .finish()
    }
}

impl CredentialProvider for MemoryCredentialProvider {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
        let found = if validate_key(key).is_ok() {
            self.lock().get(key).cloned()
        } else {
            None
        };
        let result = found.ok_or_else(|| CredentialStoreError::NotFound {
            key: key.to_owned(),
        });
        Box::pin(ready(result))
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
        let result = validate_key(key).map(|()| {
            self.lock().insert(key.to_owned(), value.clone());
        });
        Box::pin(ready(result))
    }

    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
        if validate_key(key).is_ok() {
            self.lock().remove(key);
        }
        Box::pin(ready(Ok(())))
    }

    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
        Box::pin(ready(Ok(self.list_keys(options))))
    }

    fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
        let found = validate_key(key).is_ok() && self.lock().contains_key(key);
        Box::pin(ready(Ok(found)))
    }

    fn supports_conditional_set(&self) -> bool {
        true
    }

    fn set_if_equals<'a>(
        &'a self,
        key: &'a str,
        expected: &'a SecretString,
        value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        let result = validate_key(key).and_then(|()| {
            // One lock section: the compare and the write cannot be split.
            let mut entries = self.lock();
            match entries.get_mut(key) {
                Some(current) if *current == *expected => {
                    *current = value.clone();
                    Ok(())
                }
                _ => Err(conditional_set_conflict()),
            }
        });
        Box::pin(ready(result))
    }

    fn supports_conditional_move(&self) -> bool {
        true
    }

    fn set_if_absent<'a>(
        &'a self,
        key: &'a str,
        value: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        let result = validate_key(key).and_then(|()| {
            let mut entries = self.lock();
            if entries.contains_key(key) {
                return Err(conditional_set_conflict());
            }
            entries.insert(key.to_owned(), value.clone());
            Ok(())
        });
        Box::pin(ready(result))
    }

    fn delete_if_equals<'a>(
        &'a self,
        key: &'a str,
        expected: &'a SecretString,
    ) -> CredentialFuture<'a, ()> {
        let result = validate_key(key).and_then(|()| {
            let mut entries = self.lock();
            match entries.get(key) {
                Some(current) if *current == *expected => {
                    entries.remove(key);
                    Ok(())
                }
                _ => Err(conditional_set_conflict()),
            }
        });
        Box::pin(ready(result))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::test_support::block_on;

    use super::*;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";
    const KEY_SENTINEL: &str = "key-sentinel-NAME";

    fn seeded(keys: &[&str]) -> MemoryCredentialProvider {
        let provider = MemoryCredentialProvider::new();
        for key in keys {
            block_on(provider.set(key, &SecretString::new("v"))).unwrap();
        }
        provider
    }

    fn list(provider: &MemoryCredentialProvider, options: &ListOptions) -> Vec<String> {
        block_on(provider.list(options)).unwrap()
    }

    fn strings(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    #[test]
    fn list_is_ascending_by_utf8_bytes() {
        let provider = seeded(&["b", "a", "é", "B", "aa", "鍵", "🔑", "a/b"]);
        assert_eq!(
            list(&provider, &ListOptions::new()),
            strings(&["B", "a", "a/b", "aa", "b", "é", "鍵", "🔑"])
        );
    }

    #[test]
    fn empty_provider_lists_nothing() {
        let provider = MemoryCredentialProvider::new();
        assert!(list(&provider, &ListOptions::new()).is_empty());
        assert!(provider.is_empty());
        assert_eq!(provider.len(), 0);
    }

    #[test]
    fn empty_and_absent_prefix_match_every_key() {
        let provider = seeded(&["b", "a"]);
        let all = strings(&["a", "b"]);
        assert_eq!(list(&provider, &ListOptions::new().with_prefix("")), all);
        assert_eq!(list(&provider, &ListOptions::new()), all);
    }

    #[test]
    fn prefix_range_excludes_near_miss_neighbours() {
        let provider = seeded(&[
            "ap", "app", "app.", "app/", "app/a", "app/b", "app0", "appz", "apq", "apo", "aq",
            "App/",
        ]);
        let options = ListOptions::new().with_prefix("app/");
        assert_eq!(
            list(&provider, &options),
            strings(&["app/", "app/a", "app/b"])
        );

        let options = ListOptions::new().with_prefix("app");
        assert_eq!(
            list(&provider, &options),
            strings(&["app", "app.", "app/", "app/a", "app/b", "app0", "appz"])
        );

        let options = ListOptions::new().with_prefix("apq");
        assert_eq!(list(&provider, &options), strings(&["apq"]));

        let options = ListOptions::new().with_prefix("zzz");
        assert!(list(&provider, &options).is_empty());
        let options = ListOptions::new().with_prefix("app/b/");
        assert!(list(&provider, &options).is_empty());
    }

    #[test]
    fn largest_scalar_prefix_is_handled() {
        let max = char::MAX.to_string();
        let max_a = format!("{max}a");
        let below = '\u{10FFFE}'.to_string();
        let provider = seeded(&[&max, &max_a, &below, "a"]);

        let options = ListOptions::new().with_prefix(max.as_str());
        assert_eq!(list(&provider, &options), vec![max.clone(), max_a.clone()]);

        let options = ListOptions::new().with_prefix(max_a.as_str());
        assert_eq!(list(&provider, &options), vec![max_a]);

        let doubled = format!("{max}{max}");
        let options = ListOptions::new().with_prefix(doubled);
        assert!(list(&provider, &options).is_empty());
    }

    #[test]
    fn non_ascii_prefix_matches_by_bytes() {
        let provider = seeded(&["é", "éa", "e", "ê"]);
        let options = ListOptions::new().with_prefix("é");
        assert_eq!(list(&provider, &options), strings(&["é", "éa"]));
    }

    #[test]
    fn skip_and_limit_windows() {
        let provider = seeded(&["a", "b", "c", "d", "e"]);
        let run = |skip, limit: Option<usize>| {
            let mut options = ListOptions::new().with_skip(skip);
            options.limit = limit;
            list(&provider, &options)
        };
        assert_eq!(run(0, None), strings(&["a", "b", "c", "d", "e"]));
        assert_eq!(run(2, None), strings(&["c", "d", "e"]));
        assert_eq!(run(0, Some(2)), strings(&["a", "b"]));
        assert_eq!(run(1, Some(2)), strings(&["b", "c"]));
        assert_eq!(run(3, Some(10)), strings(&["d", "e"]));
        assert_eq!(run(0, Some(5)), strings(&["a", "b", "c", "d", "e"]));
        assert_eq!(run(0, Some(usize::MAX)).len(), 5);
        assert_eq!(run(usize::MAX, Some(usize::MAX)), Vec::<String>::new());
    }

    #[test]
    fn limit_zero_and_skip_past_end_are_empty() {
        let provider = seeded(&["a", "b", "c"]);
        assert!(list(&provider, &ListOptions::new().with_limit(0)).is_empty());
        assert!(list(&provider, &ListOptions::new().with_skip(0).with_limit(0)).is_empty());
        assert!(list(&provider, &ListOptions::new().with_skip(3)).is_empty());
        assert!(list(&provider, &ListOptions::new().with_skip(4)).is_empty());
        assert!(list(&provider, &ListOptions::new().with_skip(usize::MAX)).is_empty());
        assert!(list(&provider, &ListOptions::new().with_prefix("b").with_skip(1)).is_empty());
    }

    #[test]
    fn skip_and_limit_count_inside_the_prefix() {
        let provider = seeded(&["a", "p1", "p2", "p3", "q"]);
        let options = ListOptions::new()
            .with_prefix("p")
            .with_skip(1)
            .with_limit(1);
        assert_eq!(list(&provider, &options), strings(&["p2"]));
    }

    #[test]
    fn short_page_means_the_end_and_pages_concatenate() {
        let keys = ["k1", "k2", "k3", "k4", "k5", "k6", "k7"];
        let provider = seeded(&keys);
        let size = 3;
        let mut collected = Vec::new();
        let mut skip = 0;
        loop {
            let page = list(
                &provider,
                &ListOptions::new().with_skip(skip).with_limit(size),
            );
            let short = page.len() < size;
            skip += page.len();
            collected.extend(page);
            if short {
                break;
            }
        }
        assert_eq!(collected, strings(&keys));
        assert_eq!(collected, list(&provider, &ListOptions::new()));
    }

    #[test]
    fn start_after_is_an_exclusive_cursor() {
        let provider = seeded(&["a", "b", "c", "d"]);
        let after = |cursor: &str| list(&provider, &ListOptions::new().with_start_after(cursor));
        // On, before, between and past the keys.
        assert_eq!(after("b"), strings(&["c", "d"]));
        assert_eq!(after(""), strings(&["a", "b", "c", "d"]));
        assert_eq!(after("bb"), strings(&["c", "d"]));
        assert_eq!(after("d"), Vec::<String>::new());
        assert_eq!(after("zzz"), Vec::<String>::new());
    }

    #[test]
    fn start_after_combines_with_prefix_skip_and_limit() {
        let provider = seeded(&["a", "p1", "p2", "p3", "p4", "q"]);
        let run = |cursor: &str, skip: usize, limit: Option<usize>| {
            let mut options = ListOptions::new()
                .with_prefix("p")
                .with_start_after(cursor)
                .with_skip(skip);
            options.limit = limit;
            list(&provider, &options)
        };
        // A cursor before the prefix starts at the prefix.
        assert_eq!(run("a", 0, None), strings(&["p1", "p2", "p3", "p4"]));
        assert_eq!(run("p1", 0, None), strings(&["p2", "p3", "p4"]));
        assert_eq!(run("p1", 1, Some(1)), strings(&["p3"]));
        assert_eq!(run("p", 0, Some(2)), strings(&["p1", "p2"]));
        // A cursor past the prefix is empty, also when keys follow it.
        assert_eq!(run("p4", 0, None), Vec::<String>::new());
        assert_eq!(run("pz", 0, None), Vec::<String>::new());
        assert_eq!(run("a", 9, None), Vec::<String>::new());
    }

    #[test]
    fn paging_by_cursor_collects_every_key_once() {
        let keys: Vec<String> = (0..23).map(|i| format!("k{i:02}")).collect();
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let provider = seeded(&refs);
        for size in [1, 2, 5, 23, 24] {
            let mut collected: Vec<String> = Vec::new();
            loop {
                let mut options = ListOptions::new().with_limit(size);
                if let Some(last) = collected.last() {
                    options = options.with_start_after(last.clone());
                }
                let page = list(&provider, &options);
                let short = page.len() < size;
                collected.extend(page);
                if short {
                    break;
                }
            }
            assert_eq!(collected, keys, "{size}");
        }
    }

    #[test]
    fn list_never_returns_values() {
        let provider = MemoryCredentialProvider::new();
        block_on(provider.set("k", &SecretString::new(SENTINEL))).unwrap();
        assert_eq!(list(&provider, &ListOptions::new()), strings(&["k"]));
    }

    #[test]
    fn set_get_roundtrip_and_overwrite() {
        let provider = MemoryCredentialProvider::new();
        block_on(provider.set("api", &SecretString::new("one"))).unwrap();
        assert_eq!(
            block_on(provider.get("api")).unwrap().expose_secret(),
            "one"
        );
        block_on(provider.set("api", &SecretString::new("two"))).unwrap();
        assert_eq!(
            block_on(provider.get("api")).unwrap().expose_secret(),
            "two"
        );
        assert_eq!(provider.len(), 1);
        block_on(provider.set("api", &SecretString::new(""))).unwrap();
        assert_eq!(block_on(provider.get("api")).unwrap().expose_secret(), "");
        assert!(block_on(provider.exists("api")).unwrap());
    }

    #[test]
    fn missing_key_is_not_found_with_the_key() {
        let provider = MemoryCredentialProvider::new();
        assert_eq!(
            block_on(provider.get("nope")),
            Err(CredentialStoreError::NotFound {
                key: "nope".to_owned()
            })
        );
        assert!(!block_on(provider.exists("nope")).unwrap());
    }

    #[test]
    fn delete_is_idempotent() {
        let provider = seeded(&["k", "other"]);
        block_on(provider.delete("k")).unwrap();
        block_on(provider.delete("k")).unwrap();
        block_on(provider.delete("never-existed")).unwrap();
        assert!(!block_on(provider.exists("k")).unwrap());
        assert!(matches!(
            block_on(provider.get("k")),
            Err(CredentialStoreError::NotFound { .. })
        ));
        assert!(block_on(provider.exists("other")).unwrap());
        // A key can be set again after deletion.
        block_on(provider.set("k", &SecretString::new("again"))).unwrap();
        assert_eq!(
            block_on(provider.get("k")).unwrap().expose_secret(),
            "again"
        );
    }

    #[test]
    fn invalid_key_matrix() {
        let long = "a".repeat(crate::credentials::key::MAX_KEY_BYTES + 1);
        let cases: [(&str, &str); 3] =
            [("", "empty"), ("a\0b", "contains NUL"), (&long, "too long")];
        let provider = seeded(&["keep"]);
        for (key, reason) in cases {
            assert_eq!(
                block_on(provider.set(key, &SecretString::new("v"))),
                Err(CredentialStoreError::InvalidKey { reason }),
                "set {reason}"
            );
            assert!(
                matches!(
                    block_on(provider.get(key)),
                    Err(CredentialStoreError::NotFound { .. })
                ),
                "get {reason}"
            );
            assert_eq!(block_on(provider.delete(key)), Ok(()), "delete {reason}");
            assert_eq!(block_on(provider.exists(key)), Ok(false), "exists {reason}");
        }
        assert_eq!(provider.len(), 1);
    }

    #[test]
    fn max_length_and_odd_keys_are_valid() {
        let provider = MemoryCredentialProvider::new();
        let longest = "k".repeat(crate::credentials::key::MAX_KEY_BYTES);
        for key in [longest.as_str(), "/", "\\", "..", ".", "a/../b", "鍵", "🔑"] {
            block_on(provider.set(key, &SecretString::new(key))).unwrap();
            assert_eq!(block_on(provider.get(key)).unwrap().expose_secret(), key);
        }
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let provider = Arc::new(seeded(&["a"]));
        let poisoner = Arc::clone(&provider);
        let joined = std::thread::spawn(move || {
            let _guard = poisoner.entries.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(joined.is_err());
        assert!(provider.entries.is_poisoned());

        block_on(provider.set("b", &SecretString::new("v"))).unwrap();
        assert_eq!(block_on(provider.get("a")).unwrap().expose_secret(), "v");
        assert!(block_on(provider.exists("b")).unwrap());
        assert_eq!(list(&provider, &ListOptions::new()), strings(&["a", "b"]));
        block_on(provider.delete("a")).unwrap();
        assert_eq!(provider.len(), 1);
        assert!(format!("{provider:?}").contains('1'));
    }

    #[test]
    fn debug_shows_the_count_only() {
        let provider = MemoryCredentialProvider::new();
        block_on(provider.set(KEY_SENTINEL, &SecretString::new(SENTINEL))).unwrap();
        block_on(provider.set("other", &SecretString::new(SENTINEL))).unwrap();
        for text in [format!("{provider:?}"), format!("{provider:#?}")] {
            assert!(!text.contains(SENTINEL));
            assert!(!text.contains(KEY_SENTINEL));
            assert!(!text.contains("other"));
            assert!(text.contains("MemoryCredentialProvider"));
            assert!(text.contains('2'));
        }
    }

    #[test]
    fn set_if_equals_writes_only_on_a_match() {
        use crate::credentials::provider::{
            is_conditional_set_conflict, is_conditional_set_not_supported,
        };

        let provider = seeded(&["k"]);
        assert!(provider.supports_conditional_set());
        let old = SecretString::new("v");
        let new = SecretString::new(SENTINEL);

        let stale = SecretString::new("stale");
        let error = block_on(provider.set_if_equals("k", &stale, &new)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        assert!(!is_conditional_set_not_supported(&error));
        assert_eq!(block_on(provider.get("k")).unwrap().expose_secret(), "v");

        block_on(provider.set_if_equals("k", &old, &new)).unwrap();
        assert_eq!(
            block_on(provider.get("k")).unwrap().expose_secret(),
            SENTINEL
        );
        // The old value was replaced, so it does not match.
        assert!(block_on(provider.set_if_equals("k", &old, &new)).is_err());
    }

    #[test]
    fn set_if_equals_on_an_absent_or_invalid_key_writes_nothing() {
        use crate::credentials::provider::is_conditional_set_conflict;

        let provider = seeded(&["keep"]);
        let any = SecretString::new("v");
        let new = SecretString::new(SENTINEL);
        let error = block_on(provider.set_if_equals("absent", &any, &new)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        assert_eq!(
            block_on(provider.set_if_equals("", &any, &new)),
            Err(CredentialStoreError::InvalidKey { reason: "empty" })
        );
        assert_eq!(provider.len(), 1);
        for text in [
            format!("{error}"),
            format!("{error:?}"),
            format!("{provider:?}"),
        ] {
            assert!(!text.contains(SENTINEL));
        }
    }

    #[test]
    fn conditional_move_writes_and_deletes_only_on_the_expected_state() {
        use crate::credentials::provider::is_conditional_set_conflict;

        let provider = seeded(&["k"]);
        assert!(provider.supports_conditional_move());
        let new = SecretString::new(SENTINEL);

        let error = block_on(provider.set_if_absent("k", &new)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        assert_eq!(block_on(provider.get("k")).unwrap().expose_secret(), "v");
        block_on(provider.set_if_absent("fresh", &new)).unwrap();
        assert_eq!(
            block_on(provider.get("fresh")).unwrap().expose_secret(),
            SENTINEL
        );
        assert_eq!(
            block_on(provider.set_if_absent("", &new)),
            Err(CredentialStoreError::InvalidKey { reason: "empty" })
        );

        let stale = SecretString::new("stale");
        let error = block_on(provider.delete_if_equals("k", &stale)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        assert!(block_on(provider.exists("k")).unwrap());
        block_on(provider.delete_if_equals("k", &SecretString::new("v"))).unwrap();
        assert!(!block_on(provider.exists("k")).unwrap());
        let error = block_on(provider.delete_if_equals("k", &stale)).unwrap_err();
        assert!(is_conditional_set_conflict(&error));
        assert_eq!(
            block_on(provider.delete_if_equals("", &stale)),
            Err(CredentialStoreError::InvalidKey { reason: "empty" })
        );
        for text in [format!("{error}"), format!("{error:?}")] {
            assert!(!text.contains(SENTINEL));
        }
    }

    #[test]
    fn is_send_sync_and_dyn_usable() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<MemoryCredentialProvider>();

        let provider: Arc<dyn CredentialProvider> = Arc::new(MemoryCredentialProvider::default());
        block_on(provider.set("k", &SecretString::new("v"))).unwrap();
        assert!(block_on(provider.exists("k")).unwrap());
    }

    #[test]
    fn racing_conditional_writers_have_exactly_one_winner() {
        const WRITERS: usize = 16;
        let provider = MemoryCredentialProvider::new();
        block_on(provider.set("k", &SecretString::new("start"))).unwrap();
        let barrier = std::sync::Barrier::new(WRITERS);
        let results: Vec<(usize, bool)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..WRITERS)
                .map(|writer| {
                    let provider = &provider;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let value = SecretString::new(format!("writer-{writer}"));
                        barrier.wait();
                        let result = block_on(provider.set_if_equals(
                            "k",
                            &SecretString::new("start"),
                            &value,
                        ));
                        match result {
                            Ok(()) => (writer, true),
                            Err(error) => {
                                assert!(crate::credentials::provider::is_conditional_set_conflict(
                                    &error
                                ));
                                (writer, false)
                            }
                        }
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let winners: Vec<usize> = results
            .iter()
            .filter(|(_, won)| *won)
            .map(|(writer, _)| *writer)
            .collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        let stored = block_on(provider.get("k")).unwrap();
        assert_eq!(stored.expose_secret(), format!("writer-{}", winners[0]));
    }
}

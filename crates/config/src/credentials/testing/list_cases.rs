//! List contract cases (`list_`) and namespaced wrapper cases (`namespaced_`).
//!
//! Failure details are fixed text built from operation names and error codes;
//! they never contain a key or a stored value.

use std::sync::Arc;

use super::harness::{
    CaseFuture, ContractCase, Outcome, Provider, check, expect_code, key_set, seed, succeeds,
};
use crate::credentials::error::CredentialErrorCode;
use crate::credentials::namespaced::NamespacedCredentialStore;
use crate::credentials::provider::{CredentialProvider, ListOptions};
use crate::credentials::secret::SecretString;

/// A value no other case stores; `list` must never return it.
const PROBE_VALUE: &str = "list-value-probe";

/// The list and namespaced cases.
pub(super) fn cases() -> Vec<ContractCase> {
    vec![
        ContractCase::new("list_empty_provider_lists_nothing", empty_provider),
        ContractCase::new("list_ascending_utf8_byte_order", ascending_order),
        ContractCase::new("list_prefix_excludes_near_misses", prefix_near_misses),
        ContractCase::new("list_empty_and_absent_prefix_list_everything", all_keys),
        ContractCase::new("list_char_max_prefix", char_max_prefix),
        ContractCase::new("list_limit_zero_is_empty", limit_zero),
        ContractCase::new("list_skip_past_the_end_is_empty", skip_past_end),
        ContractCase::new("list_limit_larger_than_available", limit_larger),
        ContractCase::new("list_skip_and_limit_window", skip_and_limit),
        ContractCase::new("list_skip_and_limit_inside_a_prefix", window_in_prefix),
        ContractCase::new("list_short_page_means_the_end", short_page),
        ContractCase::new("list_pages_concatenate_to_the_whole", pages_concatenate),
        ContractCase::new("list_start_after_is_an_exclusive_cursor", start_after),
        ContractCase::new("list_does_not_return_values", no_values),
        ContractCase::new("list_deleted_key_disappears", deleted_disappears),
        ContractCase::new("namespaced_namespaces_are_isolated", ns_isolated),
        ContractCase::new("namespaced_list_returns_bare_keys", ns_bare_keys),
        ContractCase::new("namespaced_prefix_and_paging", ns_prefix_and_paging),
        ContractCase::new("namespaced_empty_bare_key_is_rejected", ns_empty_key),
        ContractCase::new("namespaced_dotted_bare_key_round_trips", ns_dotted_key),
        ContractCase::new("namespaced_namespaces_nest", ns_nested),
    ]
}

// ---------------------------------------------------------------- helpers

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn sorted(mut keys: Vec<String>) -> Vec<String> {
    keys.sort();
    keys
}

/// The sorted keys of `keys` that start with `prefix`.
fn expected_for<S: AsRef<str>>(keys: &[S], prefix: &str) -> Vec<String> {
    sorted(
        keys.iter()
            .map(AsRef::as_ref)
            .filter(|key| key.starts_with(prefix))
            .map(str::to_owned)
            .collect(),
    )
}

fn prefixed(prefix: &str) -> ListOptions {
    ListOptions::new().with_prefix(prefix)
}

async fn list_with(
    provider: &dyn CredentialProvider,
    options: ListOptions,
) -> Result<Vec<String>, String> {
    succeeds("list", provider.list(&options).await)
}

async fn list_all(provider: &Provider) -> Result<Vec<String>, String> {
    list_with(provider.as_ref(), ListOptions::new()).await
}

/// Wraps `provider` in a fresh `NamespacedCredentialStore`.
fn namespaced(provider: &Provider, namespace: &str) -> Result<Provider, String> {
    let store = succeeds(
        "namespace wrapper",
        NamespacedCredentialStore::new(Arc::clone(provider), namespace),
    )?;
    let wrapped: Provider = Arc::new(store);
    Ok(wrapped)
}

async fn put(provider: &Provider, key: &str, value: &str) -> Outcome {
    succeeds("set", provider.set(key, &SecretString::new(value)).await)
}

/// Checks that `key` holds exactly `expected`.
async fn holds(provider: &Provider, key: &str, expected: &str, what: &str) -> Outcome {
    let value = succeeds("get", provider.get(key).await)?;
    check(value.expose_secret() == expected, what)
}

async fn absent(provider: &Provider, key: &str, what: &str) -> Outcome {
    expect_code(
        "get",
        provider.get(key).await,
        CredentialErrorCode::NotFound,
    )?;
    check(!succeeds("exists", provider.exists(key).await)?, what)
}

/// Pages through the listing `limit` keys at a time until a short page.
///
/// Every page must hold exactly `min(limit, remaining)` keys, where `total` is
/// the number of keys the whole listing holds. Returns the concatenated pages.
async fn page_through(
    provider: &Provider,
    prefix: Option<&str>,
    limit: usize,
    total: usize,
) -> Result<Vec<String>, String> {
    let limit = limit.max(1);
    let mut collected: Vec<String> = Vec::new();
    for _ in 0..total.div_ceil(limit).saturating_add(2) {
        let mut options = ListOptions::new()
            .with_skip(collected.len())
            .with_limit(limit);
        if let Some(prefix) = prefix {
            options = options.with_prefix(prefix);
        }
        let page = list_with(provider.as_ref(), options).await?;
        let remaining = total.saturating_sub(collected.len());
        check(
            page.len() == remaining.min(limit),
            "a page did not hold min(limit, remaining) keys",
        )?;
        let short = page.len() < limit;
        collected.extend(page);
        if short {
            return Ok(collected);
        }
    }
    Err("paging did not end with a short page".to_owned())
}

// ------------------------------------------------------------ list cases

fn empty_provider(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        check(
            list_all(&provider).await?.is_empty(),
            "an empty provider listed keys",
        )?;
        let with_prefix = list_with(provider.as_ref(), prefixed("any")).await?;
        check(with_prefix.is_empty(), "an empty provider listed a prefix")
    })
}

fn ascending_order(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        // Inserted out of order; ASCII upper/lower, digits, accented, CJK, emoji.
        let keys = [
            "😀", "日本", "中", "zebra", "é", "b", "B", "a", "A", "20", "3", "10", "Zed", "ça",
        ];
        seed(&provider, &keys).await?;
        let listed = list_all(&provider).await?;
        check(
            listed == sorted(owned(&keys)),
            "list is not in ascending UTF-8 byte order",
        )
    })
}

fn prefix_near_misses(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let keys = [
            "app", "app.", "app.x", "app/", "app/x", "app0", "apq", "App/",
        ];
        seed(&provider, &keys).await?;
        for prefix in [
            "app", "app.", "app/", "app0", "apq", "App/", "ap", "a", "A", "apr", "appp", "x",
        ] {
            let listed = list_with(provider.as_ref(), prefixed(prefix)).await?;
            check(
                listed == expected_for(&keys, prefix),
                "a prefix listing included or missed keys",
            )?;
        }
        let slash = list_with(provider.as_ref(), prefixed("app/")).await?;
        check(
            slash == owned(&["app/", "app/x"]),
            "the app/ prefix did not list exactly its own keys",
        )?;
        let miss = list_with(provider.as_ref(), prefixed("apq")).await?;
        check(miss == owned(&["apq"]), "the apq prefix leaked neighbours")
    })
}

fn all_keys(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let keys = ["b", "a/c", "a", "é"];
        seed(&provider, &keys).await?;
        let expected = sorted(owned(&keys));
        check(
            list_all(&provider).await? == expected,
            "no prefix did not list everything",
        )?;
        check(
            list_with(provider.as_ref(), prefixed("")).await? == expected,
            "the empty prefix did not list everything",
        )
    })
}

fn char_max_prefix(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let max = char::MAX.to_string();
        let keys = [
            "a".to_owned(),
            max.clone(),
            format!("{max}x"),
            format!("{max}{max}"),
            "\u{10FFFE}".to_owned(),
            "b".to_owned(),
        ];
        seed(&provider, &keys).await?;
        let listed = list_with(provider.as_ref(), prefixed(&max)).await?;
        check(
            listed == expected_for(&keys, &max),
            "the largest-scalar prefix listed the wrong keys",
        )?;
        let beyond = format!("{max}{max}{max}");
        check(
            list_with(provider.as_ref(), prefixed(&beyond))
                .await?
                .is_empty(),
            "a prefix beyond every key listed keys",
        )?;
        check(
            list_all(&provider).await? == sorted(keys.to_vec()),
            "the largest-scalar key broke the full listing",
        )
    })
}

fn limit_zero(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        seed(&provider, &key_set("k", 4)).await?;
        let none = list_with(provider.as_ref(), ListOptions::new().with_limit(0)).await?;
        check(none.is_empty(), "limit Some(0) listed keys")?;
        let skipped = ListOptions::new().with_skip(1).with_limit(0);
        check(
            list_with(provider.as_ref(), skipped).await?.is_empty(),
            "limit Some(0) with skip listed keys",
        )
    })
}

fn skip_past_end(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        seed(&provider, &key_set("k", 4)).await?;
        for skip in [4, 5, 100] {
            let listed = list_with(provider.as_ref(), ListOptions::new().with_skip(skip)).await?;
            check(listed.is_empty(), "skip at or past the end listed keys")?;
        }
        let with_limit = ListOptions::new().with_skip(10).with_limit(3);
        check(
            list_with(provider.as_ref(), with_limit).await?.is_empty(),
            "skip past the end with a limit listed keys",
        )
    })
}

fn limit_larger(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let keys = key_set("k", 5);
        seed(&provider, &keys).await?;
        for limit in [5, 6, 1000, 1_000_000] {
            let listed = list_with(provider.as_ref(), ListOptions::new().with_limit(limit)).await?;
            check(listed == keys, "a large limit did not list every key")?;
        }
        let rest = ListOptions::new().with_skip(3).with_limit(1_000_000);
        check(
            list_with(provider.as_ref(), rest).await?
                == keys.iter().skip(3).cloned().collect::<Vec<_>>(),
            "skip with a huge limit did not list the rest",
        )
    })
}

fn skip_and_limit(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let keys = key_set("k", 10);
        seed(&provider, &keys).await?;
        for (skip, limit) in [(0, 3), (3, 4), (8, 5), (9, 1), (2, 1)] {
            let options = ListOptions::new().with_skip(skip).with_limit(limit);
            let expected: Vec<String> = keys.iter().skip(skip).take(limit).cloned().collect();
            check(
                list_with(provider.as_ref(), options).await? == expected,
                "a skip and limit window listed the wrong keys",
            )?;
        }
        let skip_only = ListOptions::new().with_skip(7);
        let tail: Vec<String> = keys.iter().skip(7).cloned().collect();
        check(
            list_with(provider.as_ref(), skip_only).await? == tail,
            "skip alone listed the wrong keys",
        )
    })
}

fn window_in_prefix(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let first = key_set("a.", 5);
        let second = key_set("b.", 5);
        seed(&provider, &first).await?;
        seed(&provider, &second).await?;
        let options = prefixed("b.").with_skip(1).with_limit(2);
        let expected: Vec<String> = second.iter().skip(1).take(2).cloned().collect();
        check(
            list_with(provider.as_ref(), options).await? == expected,
            "skip and limit inside a prefix listed the wrong keys",
        )?;
        let past = prefixed("a.").with_skip(5).with_limit(2);
        check(
            list_with(provider.as_ref(), past).await?.is_empty(),
            "skip counted keys outside the prefix",
        )
    })
}

fn short_page(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        seed(&provider, &key_set("k", 7)).await?;
        // 7 keys in pages of 3 end on a short page; pages of 7 end on an empty one.
        page_through(&provider, None, 3, 7).await?;
        page_through(&provider, None, 7, 7).await?;
        page_through(&provider, None, 10, 7).await?;
        let more = list_with(provider.as_ref(), ListOptions::new().with_limit(5)).await?;
        check(more.len() == 5, "a full page was not exactly limit keys")
    })
}

fn start_after(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let first = key_set("a.", 5);
        let second = key_set("b.", 5);
        seed(&provider, &first).await?;
        seed(&provider, &second).await?;
        let all: Vec<String> = first.iter().chain(&second).cloned().collect();
        let after = |cursor: &str| ListOptions::new().with_start_after(cursor);
        let tail = |index: usize| all.iter().skip(index).cloned().collect::<Vec<_>>();
        let key_at = |keys: &[String], index: usize| keys.get(index).cloned().unwrap_or_default();
        // On a key, between keys, before every key and past every key.
        let cases = [
            (
                after(&key_at(&all, 2)),
                tail(3),
                "a cursor on a key listed it or missed one",
            ),
            (
                after("a.000x"),
                tail(1),
                "a cursor between keys listed the wrong keys",
            ),
            (after(""), tail(0), "an empty cursor did not list every key"),
            (
                after("zzz"),
                Vec::new(),
                "a cursor past every key was not empty",
            ),
        ];
        for (options, expected, what) in cases {
            check(
                list_with(provider.as_ref(), options).await? == expected,
                what,
            )?;
        }
        // With a prefix, skip and limit: the cursor applies first.
        let options = prefixed("b.")
            .with_start_after("a.")
            .with_skip(1)
            .with_limit(2);
        let expected: Vec<String> = second.iter().skip(1).take(2).cloned().collect();
        check(
            list_with(provider.as_ref(), options).await? == expected,
            "a cursor before the prefix changed the window",
        )?;
        let options = prefixed("b.")
            .with_start_after(key_at(&second, 1))
            .with_limit(2);
        let expected: Vec<String> = second.iter().skip(2).take(2).cloned().collect();
        check(
            list_with(provider.as_ref(), options).await? == expected,
            "a cursor inside the prefix listed the wrong keys",
        )?;
        let options = prefixed("a.").with_start_after(key_at(&first, 4));
        check(
            list_with(provider.as_ref(), options).await?.is_empty(),
            "a cursor past the prefix crossed into other keys",
        )?;
        // Paging by cursor collects every key once.
        let mut collected: Vec<String> = Vec::new();
        for _ in 0..all.len().saturating_add(2) {
            let mut options = ListOptions::new().with_limit(3);
            if let Some(last) = collected.last() {
                options = options.with_start_after(last.clone());
            }
            let page = list_with(provider.as_ref(), options).await?;
            let short = page.len() < 3;
            collected.extend(page);
            if short {
                break;
            }
        }
        check(
            collected == all,
            "paging by cursor did not list every key once",
        )
    })
}

fn pages_concatenate(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let mut keys = key_set("a.", 5);
        keys.extend(key_set("b.", 4));
        seed(&provider, &keys).await?;
        let whole = list_all(&provider).await?;
        for limit in [1, 2, 4, 9, 20] {
            let paged = page_through(&provider, None, limit, keys.len()).await?;
            check(paged == whole, "pages did not concatenate to the whole")?;
        }
        let whole_prefixed = list_with(provider.as_ref(), prefixed("b.")).await?;
        for limit in [1, 3] {
            let paged = page_through(&provider, Some("b."), limit, 4).await?;
            check(
                paged == whole_prefixed,
                "prefixed pages did not concatenate to the whole",
            )?;
        }
        Ok(())
    })
}

fn no_values(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        put(&provider, "api", PROBE_VALUE).await?;
        put(&provider, "db", PROBE_VALUE).await?;
        let listed = list_all(&provider).await?;
        check(
            listed == owned(&["api", "db"]),
            "list returned something other than the keys",
        )?;
        check(
            listed.iter().all(|key| !key.contains(PROBE_VALUE)),
            "list returned a stored value",
        )
    })
}

fn deleted_disappears(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let keys = key_set("k", 3);
        seed(&provider, &keys).await?;
        let (Some(first), Some(middle), Some(last)) = (keys.first(), keys.get(1), keys.get(2))
        else {
            return Err("the key set is too short".to_owned());
        };
        succeeds("delete", provider.delete(middle).await)?;
        let remaining = vec![first.clone(), last.clone()];
        check(
            list_all(&provider).await? == remaining,
            "a deleted key stayed in the listing",
        )?;
        succeeds("delete", provider.delete(middle).await)?;
        check(
            list_all(&provider).await? == remaining,
            "a repeated delete changed the listing",
        )?;
        succeeds("delete", provider.delete(first).await)?;
        succeeds("delete", provider.delete(last).await)?;
        check(
            list_all(&provider).await?.is_empty(),
            "the listing was not empty after deleting every key",
        )
    })
}

// ------------------------------------------------------ namespaced cases

fn ns_isolated(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let first = namespaced(&provider, "ns")?;
        let second = namespaced(&provider, "ns2")?;
        put(&first, "k", "value-one").await?;
        put(&second, "k", "value-two").await?;
        put(&second, "only", "value-only").await?;

        holds(
            &first,
            "k",
            "value-one",
            "the first namespace read another value",
        )
        .await?;
        holds(
            &second,
            "k",
            "value-two",
            "the second namespace read another value",
        )
        .await?;
        absent(&first, "only", "a key leaked into another namespace").await?;
        check(
            list_all(&first).await? == owned(&["k"]),
            "the first namespace listed another namespace's keys",
        )?;
        check(
            list_all(&second).await? == owned(&["k", "only"]),
            "the second namespace listed the wrong keys",
        )?;

        succeeds("delete", first.delete("k").await)?;
        absent(&first, "k", "delete did not remove the key").await?;
        holds(
            &second,
            "k",
            "value-two",
            "delete crossed into another namespace",
        )
        .await?;
        succeeds("delete", first.delete("only").await)?;
        holds(
            &second,
            "only",
            "value-only",
            "delete of a missing key crossed namespaces",
        )
        .await?;
        check(
            list_all(&first).await?.is_empty(),
            "the first namespace still listed keys",
        )
    })
}

fn ns_bare_keys(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let store = namespaced(&provider, "ns")?;
        let keys = ["b", "a", "a/c", "é"];
        seed(&store, &keys).await?;
        check(
            list_all(&store).await? == sorted(owned(&keys)),
            "namespaced list did not return the bare keys",
        )?;
        let qualified = ["ns.b", "ns.a", "ns.a/c", "ns.é"];
        check(
            list_all(&provider).await? == sorted(owned(&qualified)),
            "the wrapped provider did not hold the qualified keys",
        )?;
        holds(
            &provider,
            "ns.a",
            "seed-value",
            "the qualified key held another value",
        )
        .await
    })
}

fn ns_prefix_and_paging(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let store = namespaced(&provider, "ns")?;
        let other = namespaced(&provider, "other")?;
        let keys = [
            "app", "app.", "app.x", "app/", "app/1", "app/2", "app/3", "app0", "apq", "App/",
        ];
        seed(&store, &keys).await?;
        seed(&other, &["app/9", "app/0", "zzz"]).await?;
        for prefix in ["app", "app.", "app/", "app0", "apq", "App/", "nope", ""] {
            let listed = list_with(store.as_ref(), prefixed(prefix)).await?;
            check(
                listed == expected_for(&keys, prefix),
                "a namespaced prefix listing included or missed keys",
            )?;
        }
        let window = prefixed("app/").with_skip(1).with_limit(2);
        check(
            list_with(store.as_ref(), window).await? == owned(&["app/1", "app/2"]),
            "a namespaced window listed the wrong keys",
        )?;
        let whole = list_all(&store).await?;
        for limit in [1, 3, 20] {
            let paged = page_through(&store, None, limit, keys.len()).await?;
            check(paged == whole, "namespaced pages did not concatenate")?;
        }
        let in_prefix = expected_for(&keys, "app/");
        let paged = page_through(&store, Some("app/"), 2, in_prefix.len()).await?;
        check(
            paged == in_prefix,
            "namespaced prefixed pages did not concatenate",
        )
    })
}

fn ns_empty_key(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let store = namespaced(&provider, "ns")?;
        let value = SecretString::new("value");
        expect_code(
            "set",
            store.set("", &value).await,
            CredentialErrorCode::InvalidKey,
        )?;
        expect_code("get", store.get("").await, CredentialErrorCode::NotFound)?;
        succeeds("delete", store.delete("").await)?;
        check(
            !succeeds("exists", store.exists("").await)?,
            "the empty bare key exists",
        )?;
        // The rejected key must not have become the phantom key `ns.`.
        check(
            list_all(&provider).await?.is_empty(),
            "the empty bare key reached the wrapped provider",
        )?;
        check(
            !succeeds("exists", provider.exists("ns.").await)?,
            "the empty bare key became a phantom key",
        )?;
        check(
            list_all(&store).await?.is_empty(),
            "the namespace listed a phantom key",
        )?;
        // A real key next to it still works.
        put(&store, "real", "value").await?;
        check(
            list_all(&store).await? == owned(&["real"]),
            "the namespace listed the wrong keys after a rejected set",
        )
    })
}

fn ns_dotted_key(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let store = namespaced(&provider, "ns")?;
        let keys = ["a.b.c", ".lead", "trail.", "."];
        for key in keys {
            put(&store, key, key).await?;
        }
        for key in keys {
            holds(&store, key, key, "a dotted bare key read another value").await?;
            check(
                succeeds("exists", store.exists(key).await)?,
                "a dotted bare key did not exist",
            )?;
        }
        check(
            list_all(&store).await? == sorted(owned(&keys)),
            "dotted bare keys did not list as written",
        )?;
        holds(
            &provider,
            "ns.a.b.c",
            "a.b.c",
            "the qualified dotted key was missing",
        )
        .await?;
        succeeds("delete", store.delete("a.b.c").await)?;
        absent(&store, "a.b.c", "a dotted bare key survived delete").await
    })
}

fn ns_nested(provider: Provider) -> CaseFuture {
    Box::pin(async move {
        let outer = namespaced(&provider, "a")?;
        let inner = namespaced(&outer, "b")?;
        let sibling = namespaced(&outer, "c")?;
        put(&inner, "key", "inner").await?;
        put(&sibling, "key", "sibling").await?;
        put(&outer, "x", "outer").await?;

        holds(
            &provider,
            "a.b.key",
            "inner",
            "the nested key was not qualified a.b.key",
        )
        .await?;
        holds(
            &inner,
            "key",
            "inner",
            "the nested namespace read another value",
        )
        .await?;
        holds(
            &sibling,
            "key",
            "sibling",
            "the sibling namespace read another value",
        )
        .await?;
        check(
            list_all(&inner).await? == owned(&["key"]),
            "the nested namespace listed the wrong keys",
        )?;
        check(
            list_all(&outer).await? == owned(&["b.key", "c.key", "x"]),
            "the outer namespace listed the wrong keys",
        )?;
        check(
            list_with(outer.as_ref(), prefixed("b.")).await? == owned(&["b.key"]),
            "the outer namespace prefix listed the wrong keys",
        )?;
        succeeds("delete", inner.delete("key").await)?;
        absent(&inner, "key", "the nested key survived delete").await?;
        holds(
            &sibling,
            "key",
            "sibling",
            "delete crossed into a sibling namespace",
        )
        .await
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::future::ready;
    use std::sync::Mutex;

    use super::super::harness::{
        ContractFailure, CredentialProviderFactory, SEED_VALUE, block_on, run_cases,
    };
    use super::*;
    use crate::credentials::error::CredentialStoreError;
    use crate::credentials::provider::CredentialFuture;

    const SENTINEL: &str = "s3cr3t-sentinel-VALUE";
    /// The key the `PhantomKey` defect lists next to the stored keys.
    const PHANTOM: &str = "phantom";
    /// The value the `ListKeepsDeleted` defect leaves behind on delete.
    const TOMBSTONE: &str = "\u{0}tombstone";

    /// One way of breaking the list and namespaced contract.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Defect {
        None,
        /// Lists in descending order.
        Unsorted,
        /// Lists every key whatever the prefix.
        PrefixIgnored,
        /// The empty prefix `Some("")` matches nothing.
        EmptyPrefixMatchesNothing,
        /// Applies `skip` before the prefix filter.
        SkipBeforePrefix,
        SkipIgnored,
        /// Applies `skip` one key short, so consecutive pages overlap.
        SkipOffByOne,
        LimitIgnored,
        /// Caps every page at four keys, whatever the limit.
        LimitCapped,
        /// A page that starts past the end is padded with the last keys.
        PadsPastTheEnd,
        CursorIgnored,
        /// Treats `start_after` as inclusive.
        CursorInclusive,
        ReturnsValues,
        /// Lists a key that was never stored.
        PhantomKey,
        /// `delete` hides the value from `get` but leaves the key listed.
        ListKeepsDeleted,
        /// `exists` is true for every key.
        ExistsAlwaysTrue,
        /// Keeps only the last dot-separated segment of a key.
        NamespaceLeak,
        /// Drops the middle segments of a key with two or more dots, so
        /// nested namespaces collapse into their outer one.
        CollapsesNesting,
    }

    const ALL_DEFECTS: [Defect; 18] = [
        Defect::None,
        Defect::Unsorted,
        Defect::PrefixIgnored,
        Defect::EmptyPrefixMatchesNothing,
        Defect::SkipBeforePrefix,
        Defect::SkipIgnored,
        Defect::SkipOffByOne,
        Defect::LimitIgnored,
        Defect::LimitCapped,
        Defect::PadsPastTheEnd,
        Defect::CursorIgnored,
        Defect::CursorInclusive,
        Defect::ReturnsValues,
        Defect::PhantomKey,
        Defect::ListKeepsDeleted,
        Defect::ExistsAlwaysTrue,
        Defect::NamespaceLeak,
        Defect::CollapsesNesting,
    ];

    struct MapProvider {
        defect: Defect,
        map: Mutex<BTreeMap<String, SecretString>>,
    }

    impl MapProvider {
        fn new(defect: Defect) -> Self {
            Self {
                defect,
                map: Mutex::new(BTreeMap::new()),
            }
        }

        fn normalise(&self, key: &str) -> String {
            match self.defect {
                Defect::NamespaceLeak => key.rsplit('.').next().unwrap_or(key).to_owned(),
                Defect::CollapsesNesting => {
                    let segments: Vec<&str> = key.split('.').collect();
                    if segments.len() > 2 {
                        format!("{}.{}", segments[0], segments[segments.len() - 1])
                    } else {
                        key.to_owned()
                    }
                }
                _ => key.to_owned(),
            }
        }

        fn matches_prefix(&self, key: &str, prefix: Option<&str>) -> bool {
            match (self.defect, prefix) {
                (Defect::PrefixIgnored, _) | (_, None) => true,
                (Defect::EmptyPrefixMatchesNothing, Some("")) => false,
                (_, Some(prefix)) => key.starts_with(prefix),
            }
        }

        fn after_cursor(&self, key: &str, cursor: Option<&str>) -> bool {
            match (self.defect, cursor) {
                (Defect::CursorIgnored, _) | (_, None) => true,
                (Defect::CursorInclusive, Some(cursor)) => key >= cursor,
                (_, Some(cursor)) => key > cursor,
            }
        }
    }

    impl CredentialProvider for MapProvider {
        fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString> {
            let found = self
                .map
                .lock()
                .unwrap()
                .get(&self.normalise(key))
                .filter(|value| value.expose_secret() != TOMBSTONE)
                .cloned();
            Box::pin(ready(found.ok_or_else(|| CredentialStoreError::NotFound {
                key: key.to_owned(),
            })))
        }

        fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()> {
            let result = crate::credentials::key::validate_key(key).map(|()| {
                self.map
                    .lock()
                    .unwrap()
                    .insert(self.normalise(key), value.clone());
            });
            Box::pin(ready(result))
        }

        fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()> {
            let mut map = self.map.lock().unwrap();
            let key = self.normalise(key);
            if self.defect == Defect::ListKeepsDeleted {
                if map.contains_key(&key) {
                    map.insert(key, SecretString::new(TOMBSTONE));
                }
            } else {
                map.remove(&key);
            }
            Box::pin(ready(Ok(())))
        }

        fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool> {
            if self.defect == Defect::ExistsAlwaysTrue {
                return Box::pin(ready(Ok(true)));
            }
            Box::pin(async move {
                match self.get(key).await {
                    Ok(_) => Ok(true),
                    Err(CredentialStoreError::NotFound { .. }) => Ok(false),
                    Err(error) => Err(error),
                }
            })
        }

        fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            let map = self.map.lock().unwrap();
            let mut stored: Vec<(String, String)> = map
                .iter()
                .map(|(key, value)| (key.clone(), value.expose_secret().to_owned()))
                .collect();
            if self.defect == Defect::PhantomKey {
                stored.push((PHANTOM.to_owned(), String::new()));
                stored.sort();
            }
            let prefix = options.prefix.as_deref();
            let cursor = options.start_after.as_deref();
            let skip = match self.defect {
                Defect::SkipIgnored => 0,
                Defect::SkipOffByOne => options.skip.saturating_sub(1),
                _ => options.skip,
            };
            let selected: Vec<(String, String)> = if self.defect == Defect::SkipBeforePrefix {
                stored
                    .into_iter()
                    .filter(|(key, _)| self.after_cursor(key, cursor))
                    .skip(skip)
                    .filter(|(key, _)| self.matches_prefix(key, prefix))
                    .collect()
            } else {
                stored
                    .into_iter()
                    .filter(|(key, _)| self.matches_prefix(key, prefix))
                    .filter(|(key, _)| self.after_cursor(key, cursor))
                    .skip(skip)
                    .collect()
            };
            let mut keys: Vec<String> = selected
                .into_iter()
                .map(|(key, value)| {
                    if self.defect == Defect::ReturnsValues {
                        format!("{key}={value}")
                    } else {
                        key
                    }
                })
                .collect();
            if self.defect == Defect::Unsorted {
                keys.reverse();
            }
            let limit = match self.defect {
                Defect::LimitIgnored => usize::MAX,
                Defect::LimitCapped => options.limit.unwrap_or(usize::MAX).min(4),
                _ => options.limit.unwrap_or(usize::MAX),
            };
            let mut page: Vec<String> = keys.into_iter().take(limit).collect();
            if self.defect == Defect::PadsPastTheEnd
                && page.is_empty()
                && let Some(limit) = options.limit
            {
                let all: Vec<String> = map.keys().cloned().collect();
                page = all.iter().rev().take(limit).rev().cloned().collect();
            }
            Box::pin(ready(Ok(page)))
        }
    }

    struct DefectFactory(Defect);

    impl CredentialProviderFactory for DefectFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            let provider: Provider = Arc::new(MapProvider::new(self.0));
            Box::pin(ready(Ok(provider)))
        }
    }

    /// Every operation fails with an error whose key is the sentinel.
    struct ErrorProvider;

    impl CredentialProvider for ErrorProvider {
        fn get<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, SecretString> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }

        fn set<'a>(&'a self, _key: &'a str, _value: &'a SecretString) -> CredentialFuture<'a, ()> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }

        fn delete<'a>(&'a self, _key: &'a str) -> CredentialFuture<'a, ()> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }

        fn list<'a>(&'a self, _options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>> {
            Box::pin(ready(Err(CredentialStoreError::NotFound {
                key: SENTINEL.to_owned(),
            })))
        }
    }

    struct ErrorFactory;

    impl CredentialProviderFactory for ErrorFactory {
        fn create<'a>(&'a self, _case: &'a str) -> CredentialFuture<'a, Provider> {
            let provider: Provider = Arc::new(ErrorProvider);
            Box::pin(ready(Ok(provider)))
        }
    }

    fn run(factory: &dyn CredentialProviderFactory) -> Vec<ContractFailure> {
        block_on(run_cases(factory, &cases())).unwrap()
    }

    /// The failure of the one case `name` of this file under `defect`.
    fn failure_of(defect: Defect, name: &str) -> Option<ContractFailure> {
        let case: Vec<ContractCase> = cases()
            .into_iter()
            .filter(|case| case.name == name)
            .collect();
        assert_eq!(case.len(), 1, "no case named {name}");
        block_on(run_cases(&DefectFactory(defect), &case))
            .unwrap()
            .pop()
    }

    /// Every defect and the case that must catch it.
    const CAUGHT_BY: &[(Defect, &str)] = &[
        (Defect::PhantomKey, "list_empty_provider_lists_nothing"),
        (Defect::Unsorted, "list_ascending_utf8_byte_order"),
        (Defect::PrefixIgnored, "list_prefix_excludes_near_misses"),
        (
            Defect::EmptyPrefixMatchesNothing,
            "list_empty_and_absent_prefix_list_everything",
        ),
        (Defect::PrefixIgnored, "list_char_max_prefix"),
        (Defect::LimitIgnored, "list_limit_zero_is_empty"),
        (Defect::SkipIgnored, "list_skip_past_the_end_is_empty"),
        (Defect::PadsPastTheEnd, "list_skip_past_the_end_is_empty"),
        (Defect::LimitCapped, "list_limit_larger_than_available"),
        (Defect::SkipIgnored, "list_skip_and_limit_window"),
        (Defect::SkipOffByOne, "list_skip_and_limit_window"),
        (
            Defect::SkipBeforePrefix,
            "list_skip_and_limit_inside_a_prefix",
        ),
        (Defect::PadsPastTheEnd, "list_short_page_means_the_end"),
        (Defect::LimitCapped, "list_short_page_means_the_end"),
        (Defect::SkipOffByOne, "list_pages_concatenate_to_the_whole"),
        (
            Defect::CursorIgnored,
            "list_start_after_is_an_exclusive_cursor",
        ),
        (
            Defect::CursorInclusive,
            "list_start_after_is_an_exclusive_cursor",
        ),
        (Defect::ReturnsValues, "list_does_not_return_values"),
        (Defect::ListKeepsDeleted, "list_deleted_key_disappears"),
        (Defect::NamespaceLeak, "namespaced_namespaces_are_isolated"),
        (Defect::NamespaceLeak, "namespaced_list_returns_bare_keys"),
        (Defect::SkipIgnored, "namespaced_prefix_and_paging"),
        (Defect::PrefixIgnored, "namespaced_prefix_and_paging"),
        (Defect::PhantomKey, "namespaced_empty_bare_key_is_rejected"),
        (
            Defect::ExistsAlwaysTrue,
            "namespaced_empty_bare_key_is_rejected",
        ),
        (
            Defect::NamespaceLeak,
            "namespaced_dotted_bare_key_round_trips",
        ),
        (
            Defect::CollapsesNesting,
            "namespaced_dotted_bare_key_round_trips",
        ),
        (Defect::CollapsesNesting, "namespaced_namespaces_nest"),
        (Defect::NamespaceLeak, "namespaced_namespaces_nest"),
    ];

    #[test]
    fn case_names_are_unique_and_grouped() {
        let all = cases();
        let mut names: Vec<_> = all.iter().map(|case| case.name).collect();
        assert!(
            names
                .iter()
                .all(|name| name.starts_with("list_") || name.starts_with("namespaced_"))
        );
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn a_correct_provider_passes_every_case() {
        let failures = run(&DefectFactory(Defect::None));
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn each_defect_is_caught_by_its_case() {
        for (defect, case) in CAUGHT_BY {
            let failure = failure_of(*defect, case);
            assert!(failure.is_some(), "{defect:?} passed {case}");
            assert_eq!(failure.unwrap().case, *case);
        }
    }

    #[test]
    fn every_case_that_a_provider_can_break_has_a_defect() {
        // Every list and namespaced case observes the provider, so none is
        // provider-independent.
        let provider_independent: [&str; 0] = [];
        for case in cases() {
            let covered = CAUGHT_BY.iter().any(|(_, name)| *name == case.name);
            assert!(
                covered || provider_independent.contains(&case.name),
                "no defect exercises {}",
                case.name
            );
        }
    }

    #[test]
    fn every_defect_is_caught_by_some_case() {
        for defect in ALL_DEFECTS {
            if defect == Defect::None {
                continue;
            }
            assert!(
                CAUGHT_BY.iter().any(|(caught, _)| *caught == defect),
                "{defect:?} has no case in CAUGHT_BY"
            );
        }
    }

    #[test]
    fn a_provider_listing_foreign_keys_makes_the_wrapper_fail_list() {
        let provider: Provider = Arc::new(MapProvider::new(Defect::PrefixIgnored));
        block_on(provider.set("other.bad", &SecretString::new("v")))
            .unwrap()
            .unwrap();
        let store = namespaced(&provider, "ns").unwrap();
        let result = block_on(store.list(&ListOptions::new())).unwrap();
        assert!(matches!(
            result,
            Err(CredentialStoreError::KeyPrefixMismatch { .. })
        ));
    }

    #[test]
    fn no_failure_detail_contains_a_stored_value_or_error_text() {
        let mut factories: Vec<Box<dyn CredentialProviderFactory>> = vec![Box::new(ErrorFactory)];
        for defect in ALL_DEFECTS {
            factories.push(Box::new(DefectFactory(defect)));
        }
        let mut seen = 0;
        for factory in &factories {
            for failure in run(factory.as_ref()) {
                seen += 1;
                let text = failure.to_string();
                for forbidden in [
                    SENTINEL,
                    SEED_VALUE,
                    PROBE_VALUE,
                    "value-one",
                    "value-two",
                    TOMBSTONE,
                ] {
                    assert!(!text.contains(forbidden), "{text}");
                }
            }
        }
        assert!(seen > 0);
    }
}

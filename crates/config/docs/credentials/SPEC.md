# Credential store specification

Feature `credentials`, in `pawells_config::credentials`. Every item except the `testing` submodule has that module as its only public path.

## Purpose

- A provider contract, `CredentialProvider`: `get`, `set`, `delete`, `list` and `exists` over string keys and secret values.
- `SecretString`, the value type: it never prints its content and wipes its buffer on drop.
- `CredentialStore`, a registry holding one provider per namespace.
- `NamespacedCredentialStore`, a key-prefix isolation wrapper that is itself a `CredentialProvider`.
- `MemoryCredentialProvider`, an in-memory provider for tests and local development.
- `CredentialStoreError`, a coded, value-free error enum.
- Feature `testing`: a provider contract suite in `credentials::testing`.

The crate ships no persistent backend and performs no encryption. `CipherError`, `CredentialStoreError::Cipher` and `CredentialStoreError::ReservedKey` exist so that an encrypting provider can report failures.

## Async model

No executor, a dyn-compatible trait, boxed non-`Send` futures and `Send + Sync` provider objects.

```rust
pub type CredentialFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, CredentialStoreError>> + 'a>>;
```

- Futures depend on `core::future::Future` and `core::pin::Pin` only. They are not `Send`, so the surface is the same on wasm32. The provider object is `Send + Sync`, so `Arc<dyn CredentialProvider>` can be shared across threads; a provider that wraps a non-`Send` host handle acquires it inside each call. With tokio use a current-thread runtime, a `LocalSet`, or `block_on` on a dedicated thread.
- `async fn` in the trait is not used because it is not dyn-compatible. The inherent `async fn` methods on `CredentialStore` are fine because the facade is a concrete type.
- No lock is held across an await.
- Tests drive futures with a `Waker::noop()` poll loop (`testing::block_on`, or a few lines on `std::pin::pin!`). A hand-built `RawWaker` needs `unsafe` and is not used. Such a loop suits only futures that complete without an external wakeup (in-memory or synchronous-backed providers).

## SecretString

```rust
#[derive(Clone)]            // Debug is hand-written and redacting
pub struct SecretString { /* String */ }
impl SecretString {
    pub fn new(value: impl Into<String>) -> Self;
    pub fn expose_secret(&self) -> &str;
    pub fn into_exposed(self) -> String;
    pub fn is_empty(&self) -> bool;
}
impl From<String> for SecretString {}
impl From<&str> for SecretString {}
impl PartialEq for SecretString {}   // Eq as well
impl fmt::Debug for SecretString {}  // always "SecretString(<redacted>)"
```

- The value is stored verbatim: no trimming, normalising or encoding. The empty string is a valid value.
- There is no `Display`, `Hash`, `Ord`, `Default`, `Serialize` or `AsRef<str>`; the only ways out are `expose_secret` and `into_exposed`, which makes every read greppable.
- `Debug` carries neither the content nor the length, in `{:?}` and `{:#?}` alike. Structures that contain a `SecretString` and derive `Debug` therefore stay value-free.
- `PartialEq` is length-then-fold: values of different byte length are unequal; otherwise every byte pair is XOR-folded with no early exit, the accumulator passes through `core::hint::black_box` at each step, and the values are equal when the fold is zero. The time is meant to depend on the lengths only. It is best-effort timing hygiene, not a guaranteed constant-time comparison and not a security boundary.
- Dropping a `SecretString` overwrites its buffer (`Zeroize` on the inner `String`). `into_exposed` moves the content out, so the caller owns the wiping of the returned `String`. Copies made by `Clone`, by a store or by an allocator are out of this type's control, and there is no memory locking.

## Keys and namespaces

A key is a `&str`. `validate_key` is the single predicate for key validity; the memory provider, `NamespacedCredentialStore` and every provider crate call it, so providers accept and reject the same keys.

```rust
pub const MAX_KEY_BYTES: usize = 1024;
pub fn validate_key(key: &str) -> Result<(), CredentialStoreError>;
```

- A key is valid when it is non-empty, at most `MAX_KEY_BYTES` BYTES (UTF-8, not characters) and contains no NUL. The checks run in that order.
- An invalid key is `InvalidKey { reason }` with a fixed reason: `"empty"`, `"too long"` or `"contains NUL"`. The key text is never echoed.
- No other character is restricted. `/`, `\`, `..`, `.` and non-ASCII text are valid. Path-safety rules belong to a consumer that builds composite keys, not to the store.
- The result of each method for an invalid key is in the table under [The provider contract](#the-provider-contract). A `list` prefix is not a key and is not validated: any string is accepted and matches the keys it prefixes.
- Providers make no store call for an invalid key.

```rust
pub const DEFAULT_NAMESPACE: &str = "";
pub const NAMESPACE_SEPARATOR: char = '.';
pub const MAX_NAMESPACE_BYTES: usize = 256;
pub fn validate_namespace(namespace: &str) -> Result<(), CredentialStoreError>;
```

- A namespace is valid when it is non-empty, at most `MAX_NAMESPACE_BYTES` (256) bytes and contains no `.`; there is no other restriction. The checks run in that order. An invalid namespace is `NamespaceInvalid { reason }` with reason `"empty"`, `"too long"` or `"contains a dot"`; the namespace is not echoed.
- The cap keeps a namespaced view usable: its bare-key limit is `MAX_KEY_BYTES - (namespace.len() + 1)`, at least 767 bytes for one level (see [NamespacedCredentialStore](#namespacedcredentialstore)).
- `DEFAULT_NAMESPACE` (the empty string) is valid only as a registry label in `CredentialStore`; `NamespacedCredentialStore` rejects it.
- "Namespace" names two things: in `CredentialStore` it is a registry label that selects a provider (any string, keys unchanged); in `NamespacedCredentialStore` it is a validated key prefix. Both rustdocs cross-reference the difference.

## The provider contract

```rust
pub trait CredentialProvider: Send + Sync {
    fn get<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, SecretString>;
    fn set<'a>(&'a self, key: &'a str, value: &'a SecretString) -> CredentialFuture<'a, ()>;
    fn delete<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, ()>;
    fn list<'a>(&'a self, options: &'a ListOptions) -> CredentialFuture<'a, Vec<String>>;
    fn exists<'a>(&'a self, key: &'a str) -> CredentialFuture<'a, bool>;   // defaulted
    fn max_key_bytes(&self) -> usize;                                      // defaulted: MAX_KEY_BYTES
    fn supports_conditional_set(&self) -> bool;                            // defaulted: false
    fn set_if_equals<'a>(&'a self, key: &'a str, expected: &'a SecretString, value: &'a SecretString)
        -> CredentialFuture<'a, ()>;                                       // defaulted: not supported
    fn supports_conditional_move(&self) -> bool;                           // defaulted: false
    fn set_if_absent<'a>(&'a self, key: &'a str, value: &'a SecretString)
        -> CredentialFuture<'a, ()>;                                       // defaulted: not supported
    fn delete_if_equals<'a>(&'a self, key: &'a str, expected: &'a SecretString)
        -> CredentialFuture<'a, ()>;                                       // defaulted: not supported
}

pub const fn conditional_set_not_supported() -> CredentialStoreError;
pub const fn conditional_set_conflict() -> CredentialStoreError;
pub fn is_conditional_set_not_supported(error: &CredentialStoreError) -> bool;
pub fn is_conditional_set_conflict(error: &CredentialStoreError) -> bool;

#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
    pub prefix: Option<String>,
    pub skip: usize,
    pub limit: Option<usize>,
    pub start_after: Option<String>,                           // continuation cursor, exclusive
}
impl ListOptions {
    pub const fn new() -> Self;                                // every key, from the start
    pub fn with_prefix(self, prefix: impl Into<String>) -> Self;
    pub const fn with_skip(self, skip: usize) -> Self;
    pub const fn with_limit(self, limit: usize) -> Self;
    pub fn with_start_after(self, key: impl Into<String>) -> Self;
    pub fn matches(&self, key: &str) -> bool;                  // the prefix and cursor filters
}
```

`exists` has a default body that calls `get` and maps `NotFound` to `false`, propagating every other error; providers that can answer without reading the value override it. A new optional method is always defaulted, so adding one never breaks an implementer.

| Method | Contract |
|---|---|
| `get(key)` | The stored value, verbatim. A missing or invalid key is `NotFound { key }`. Other failures are the provider's coded errors. |
| `set(key, value)` | Stores or overwrites; the stored value equals `value` exactly (including `""`). An invalid key is `InvalidKey`; no store call is made. |
| `delete(key)` | Idempotent: deleting a missing or invalid key succeeds. After success, `get` is `NotFound`. |
| `exists(key)` | `true` exactly when `get` would succeed. A missing or invalid key is `Ok(false)`. |
| `list(options)` | See below. |
| `max_key_bytes()` | The longest key, in UTF-8 bytes, the provider accepts; `MAX_KEY_BYTES` by default. A provider that changes keys before it stores them overrides it with the limit a caller's key has (`NamespacedCredentialStore`: the wrapped limit less `<namespace>.`). A valid key longer than it is an invalid key for that provider, with the per-operation results above. It is between 1 and `MAX_KEY_BYTES`; the contract suite checks that and builds its key-length cases from it. |
| `set_if_equals(key, expected, value)` | Compare-and-set on the stored bytes: replaces the value with `value` only when the stored value equals `expected`, as one atomic step. A mismatch or a missing key is the conflict error and writes nothing; an invalid key is `InvalidKey`. The default body is the not-supported error without touching the store. |
| `supports_conditional_set()` | `false` by default. A provider that overrides `set_if_equals` returns `true`; the contract suite runs the conditional-write cases only for such providers. |
| `set_if_absent(key, value)` | Create-if-absent as one atomic step: an existing entry is the conflict error and nothing is written; an invalid key is `InvalidKey`. The default body is the not-supported error without touching the store. |
| `delete_if_equals(key, expected)` | Deletes the entry only when its stored value equals `expected`, as one atomic step; a mismatch or a missing key is the conflict error and nothing is deleted. The default body is the not-supported error. |
| `supports_conditional_move()` | `false` by default. A provider that overrides `set_if_absent` or `delete_if_equals` overrides both and returns `true`. The contract suite runs the five `crud_move_*` cases only for a provider that advertises it. |

The conflict and not-supported errors are the dedicated variants `CredentialStoreError::ConditionalSetConflict` (code `CONDITIONAL_SET_CONFLICT`) and `CredentialStoreError::ConditionalSetNotSupported` (code `CONDITIONAL_SET_NOT_SUPPORTED`); the functions `conditional_set_conflict`, `conditional_set_not_supported`, `is_conditional_set_conflict` and `is_conditional_set_not_supported` build and test them. Neither carries a value, and neither is a `StoreFailure`. A provider crate builds the conflict from `conditional_set_conflict()` when its atomic filtered write matches nothing.

Results for an invalid key, per operation: `set` is `InvalidKey`, `get` is `NotFound`, `delete` is `Ok`, `exists` is `Ok(false)`.

`list` contract (the same for every provider; `testing` enforces it):

1. The result holds the keys that start with `options.prefix` (byte-wise `str::starts_with`; `None` and `Some("")` match every key) and, when `options.start_after` is set, are strictly greater than it in byte order, sorted ascending by UTF-8 byte order, which equals Unicode scalar-value order. Duplicates never occur. The cursor need not be a stored key; a cursor before the prefix starts at the prefix, and a cursor at or past the last matching key gives `[]`. `ListOptions::matches` is this filter.
2. The cursor applies before `skip` and `limit`. `skip` drops that many keys from the front of the sorted matching set; `limit` then keeps at most that many (`None` is every remaining key; there is no provider-specific default limit). `Some(0)`, or a `skip` at or beyond the matching count, gives `[]`.
3. A provider returns exactly `min(limit, remaining)` keys, never fewer unless the matching set is exhausted. A page shorter than `limit` therefore means the end, and callers may terminate on it.
4. Concatenating pages of size `n > 0` while stepping `skip` by `n`, or while passing the last key of each page as `start_after` with `skip` 0, reproduces the unpaginated result when the store is not modified in between. There is no snapshot isolation: a concurrent writer can make a paged scan skip or repeat a key (a cursor walk is not shifted by deletes before the cursor, a `skip` walk is).
5. Paging by cursor is the efficient form: a provider with an ordered index (a sorted map, a database index, a key range scan) serves each page in O(log n + page), while a growing `skip` makes collecting n keys walk about n²/(2·page) entries. Every provider honours the cursor; the contract case `list_start_after_is_an_exclusive_cursor` checks it.
6. Values are never part of the result.

Concurrency: a `set` racing another `set` of one key leaves one of the two values (last writer wins); no operation observes a half-written value.

## CredentialStore

A registry holding at most one provider per namespace.

```rust
pub struct CredentialStore { /* RwLock<BTreeMap<String, Arc<dyn CredentialProvider>>> */ }
impl CredentialStore {
    pub const fn new() -> Self;
    pub fn register_provider(&self, provider: Arc<dyn CredentialProvider>) -> Result<(), CredentialStoreError>;   // default namespace
    pub fn register_provider_in(&self, namespace: impl Into<String>, provider: Arc<dyn CredentialProvider>) -> Result<(), CredentialStoreError>;
    pub fn provider(&self, namespace: &str) -> Result<Arc<dyn CredentialProvider>, CredentialStoreError>;
    pub fn default_provider(&self) -> Result<Arc<dyn CredentialProvider>, CredentialStoreError>;
    pub async fn get(&self, key: &str) -> Result<SecretString, CredentialStoreError>;                // default namespace
    pub async fn set(&self, key: &str, value: &SecretString) -> Result<(), CredentialStoreError>;
    pub async fn delete(&self, key: &str) -> Result<(), CredentialStoreError>;
    pub async fn exists(&self, key: &str) -> Result<bool, CredentialStoreError>;
    pub async fn list(&self, options: &ListOptions) -> Result<Vec<String>, CredentialStoreError>;
}
impl Default for CredentialStore {}
impl fmt::Debug for CredentialStore {}     // the registered namespace labels only
```

- `register_provider(p)` is `register_provider_in("", p)`. A second registration for a namespace is `ProviderAlreadyRegistered`; registrations are permanent for the instance's life (there is no unregister). Any string is a valid registry label, including `""` and labels with dots; `validate_namespace` is not applied here.
- `provider(ns)` is `ProviderNotRegistered` when the namespace has no provider; `default_provider()` is `provider("")`. The error renders the default namespace as `(default)`.
- The data methods are shortcuts on the default namespace: each resolves `default_provider()` (cloning the `Arc` out of the registry) and delegates, so they add `ProviderNotRegistered` to the provider's errors. For another namespace, take the handle: `store.provider("prod")?.get("api").await`.
- The registry lock is a read-write lock: lookups share it and only a registration takes it exclusively. It is held only for a lookup or insert, never across an await; a poisoned lock is recovered with `PoisonError::into_inner`. Namespaces are stored in a `BTreeMap`, so any listing is deterministic.
- The facade does not implement `CredentialProvider`.

## NamespacedCredentialStore

A namespace-scoped view over a provider.

```rust
pub struct NamespacedCredentialStore { /* Arc<dyn CredentialProvider>, namespace, prefix */ }
impl NamespacedCredentialStore {
    pub fn new(provider: Arc<dyn CredentialProvider>, namespace: impl Into<String>) -> Result<Self, CredentialStoreError>;
    pub fn namespace(&self) -> &str;
}
impl CredentialProvider for NamespacedCredentialStore {}
impl fmt::Debug for NamespacedCredentialStore {}   // the namespace only
```

- `new` runs `validate_namespace`; failure is `NamespaceInvalid`.
- The wrapped provider only sees qualified keys `<namespace>.<key>`. Two instances with different namespaces over one provider never read each other's keys: a qualified key of namespace `a` starts with `a.`, and `a.` is not a prefix of `ab.x` because a namespace contains no dot.
- `supports_conditional_move` follows the wrapped provider; `set_if_absent` and `delete_if_equals` validate the bare key and forward the qualified key.
- `supports_conditional_set` follows the wrapped provider; `set_if_equals` validates the bare key like `set` and forwards the qualified key with `expected` and the new value unchanged.
- `max_key_bytes()` is the wrapped provider's `max_key_bytes()` less the prefix length `namespace.len() + 1` (saturating): `MAX_KEY_BYTES - (namespace.len() + 1)` over a root provider, at least 767 bytes because of `MAX_NAMESPACE_BYTES`, and each nested level subtracts its own prefix. The qualified key of a bare key within it always fits the wrapped provider.
- `get`, `set`, `delete`, `exists` and the conditional operations validate the bare key first with `validate_key` and the view's `max_key_bytes()` (a longer key is `InvalidKey { reason: "too long" }`), with the contract's results for an invalid key and without calling the wrapped provider (so the bare empty key never becomes the phantom qualified key `ns.`), then forward the qualified key. The view passes the whole contract suite, the key-length cases included.
- `get` reports `NotFound` with the BARE key the caller asked for: a `NotFound` from the wrapped provider is re-keyed, so the qualified key does not leak. Every other error passes through unchanged.
- `list` queries the wrapped provider with the prefix `<namespace>.<prefix>` (just `<namespace>.` for none or an empty one), passing `skip` and `limit` through, so they count keys inside the namespace, and the cursor qualified as `<namespace>.<start_after>` (every key of the namespace starts with the prefix, so the order inside it is unchanged). Each returned key has the namespace prefix stripped in place (the returned string is reused); a returned key without it is `KeyPrefixMismatch { expected_prefix: "<namespace>.", qualified_key }` (a defence against a non-conforming wrapped provider), and the whole call fails.
- A namespaced store wraps a raw provider, a provider taken from a `CredentialStore`, or another namespaced store, and can itself be registered with a `CredentialStore`. Layering two namespaces joins them with a dot (`a.b.key`).
- Bare keys may contain `.`.

## MemoryCredentialProvider

```rust
pub struct MemoryCredentialProvider { /* Mutex<BTreeMap<String, SecretString>> */ }
impl MemoryCredentialProvider {
    pub fn new() -> Self;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl Default for MemoryCredentialProvider {}
impl CredentialProvider for MemoryCredentialProvider {}
impl fmt::Debug for MemoryCredentialProvider {}    // the entry count only
```

- For tests and local development: values live in process memory and vanish on exit. It holds secrets in clear.
- `BTreeMap` order is the contract order, so `list` is a range scan from the later of the prefix (included) and the `start_after` cursor (excluded), then `take_while` the prefix still matches, then `skip` and `take`. No sort and no prefix successor. A page by cursor costs O(log n + page); a `skip` is walked.
- `exists` is the defaulted method, so it follows `get`.
- `supports_conditional_set` is true and `set_if_equals` compares and writes inside one lock section, so it is atomic against every other operation on the provider. `supports_conditional_move` is true; `set_if_absent` and `delete_if_equals` are likewise one lock section each.
- The mutex is taken inside synchronous sections only. A poisoned lock is recovered. `list` holds it while it scans and clones the page; this is accepted for a test and development provider, and a caller that pages with the cursor and a bounded `limit` keeps the section short.
- Every future is ready on first poll.

## Errors

```rust
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CredentialStoreError {
    NotFound { key: String },
    InvalidKey { reason: &'static str },
    NamespaceInvalid { reason: &'static str },
    ProviderNotRegistered { namespace: String },
    ProviderAlreadyRegistered { namespace: String },
    KeyPrefixMismatch { expected_prefix: String, qualified_key: String },
    StoreFailure { operation: &'static str, backend_code: Option<&'static str> },
    ConditionalSetConflict,
    ConditionalSetNotSupported,
    SetContention { attempts: usize },
    ReservedKey { key: String },
    Cipher { error: CipherError },
}
impl CredentialStoreError { pub const fn code(&self) -> CredentialErrorCode; }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum CredentialErrorCode {
    NotFound, InvalidKey, NamespaceInvalid, ProviderNotRegistered, ProviderAlreadyRegistered,
    KeyPrefixMismatch, StoreFailure, ConditionalSetConflict, ConditionalSetNotSupported,
    SetContention, ReservedKey, Cipher,
}
impl CredentialErrorCode { pub const fn as_str(self) -> &'static str; }   // also Display
```

| Variant | `code().as_str()` | Display text | Raised when |
|---|---|---|---|
| `NotFound` | `CREDENTIAL_NOT_FOUND` | `Credential key "<key>" not found.` | `get` of an absent or invalid key. |
| `InvalidKey` | `INVALID_KEY` | `Invalid credential key: <reason>.` | `set` or a conditional write received a key that fails `validate_key`. |
| `NamespaceInvalid` | `CREDENTIAL_NAMESPACE_INVALID` | `Invalid credential namespace: <reason>.` | `NamespacedCredentialStore::new` received an invalid namespace. |
| `ProviderNotRegistered` | `CREDENTIAL_PROVIDER_NOT_REGISTERED` | `No credential provider is registered for namespace <ns>.` | The facade has no provider for the namespace. |
| `ProviderAlreadyRegistered` | `CREDENTIAL_PROVIDER_ALREADY_REGISTERED` | `A credential provider is already registered for namespace <ns>.` | A second registration for one namespace. |
| `KeyPrefixMismatch` | `CREDENTIAL_KEY_PREFIX_MISMATCH` | `Credential key "<qualified_key>" does not start with prefix "<expected_prefix>".` | A wrapped provider returned a key outside the namespace. |
| `StoreFailure` | `STORE_FAILURE` | `Credential store operation "<operation>" failed.` or, with a code, `Credential store operation "<operation>" failed (<backend_code>).` | The backend operation failed. `operation` names the provider operation; `backend_code` is a fixed code string of the backend, or `None`. |
| `ConditionalSetConflict` | `CONDITIONAL_SET_CONFLICT` | `Credential conditional set conflicted with the stored value.` | A conditional operation found a different value or no value, or `set_if_absent` found an entry; nothing was written or deleted. |
| `ConditionalSetNotSupported` | `CONDITIONAL_SET_NOT_SUPPORTED` | `Credential provider does not support a conditional set.` | A conditional operation on a provider that does not implement it. |
| `SetContention` | `SET_CONTENTION` | `Credential set gave up after <attempts> contended attempts.` | A provider's bounded write loop ran out of attempts. |
| `ReservedKey` | `CREDENTIAL_KEY_RESERVED` | `Credential key "<key>" is reserved for encryption keys.` | An encrypting provider refused an operation on a name reserved for master keys. The crate reserves no name itself. |
| `Cipher` | `CREDENTIAL_CIPHER_FAILURE` | `Credential cipher failure: <CipherError text>` | An encryption layer failed; `error` holds the [`CipherError`](#cipher-errors). |

- `<ns>` is `"<namespace>"` in quotes, or `(default)` without quotes for the empty namespace.
- Every key, prefix and namespace in a message (`<key>` of `NotFound` and `ReservedKey`, `<qualified_key>`, `<expected_prefix>`, `<ns>`) is written with Rust string escaping (`{:?}`: quotes, `\n`, `\r`, `\u{1b}`, `\"`, `\\`), after the text is cut to `MAX_KEY_BYTES` bytes at a character boundary; a cut text has `...` after the closing quote. A key with control characters or newlines therefore cannot forge log lines, and an overlong key (an invalid key given to `get`) cannot inflate the message. The error fields hold the text unchanged. `tests/testing_contract.rs` pins this for the memory and namespaced providers.
- Message style: every `CredentialStoreError` and `CipherError` message is a capitalised sentence ending with a full stop. The test harness's `HarnessError` keeps the lower-case, unpunctuated style usual for test harnesses (`future still pending after {polls} polls`), and a `ContractFailure` displays as `case: detail`.
- The code strings (`CREDENTIAL_*`, `INVALID_KEY`, `STORE_FAILURE`, `SET_CONTENTION`) are stable identifiers, listed above, that logs and metrics can rely on. All provider-level failures share this one enum because a provider crate cannot extend a Rust enum.
- Conversions from backend errors live in provider crates; this crate has no dependency on any backend.
- Messages and `Debug` are value-free: operation names, fixed reasons, keys, namespaces and backend code strings only. They never contain a credential value. No variant has a `source`; a provider drops the backend error after reducing it to a code, because backend errors can echo rejected content.
- `CredentialStoreError`, `CredentialErrorCode` and `CipherError` are `#[non_exhaustive]`, so adding a variant is non-breaking.

### Cipher errors

`CipherError` is what an encrypting provider reports through `CredentialStoreError::Cipher`; the crate itself never raises it. `UnknownKeyId` carries `key_id: String` and `InvalidKeyRing` carries `reason: &'static str`. `CipherError::code()` returns the stable code.

| Variant | `code()` | Display text |
|---|---|---|
| `Malformed` | `CIPHER_MALFORMED` | `Encrypted value is malformed.` |
| `UnsupportedVersion` | `CIPHER_UNSUPPORTED_VERSION` | `Encrypted value has an unsupported format version.` |
| `UnknownKeyId` | `CIPHER_UNKNOWN_KEY_ID` | `Encryption key id "{key_id}" is not loaded.` |
| `DecryptionFailed` | `CIPHER_DECRYPTION_FAILED` | `Encrypted value could not be decrypted.` |
| `EncryptionFailed` | `CIPHER_ENCRYPTION_FAILED` | `Secret value could not be encrypted.` |
| `TooLarge` | `CIPHER_TOO_LARGE` | `Secret value is too large to encrypt.` |
| `PlaintextRejected` | `CIPHER_PLAINTEXT_REJECTED` | `Stored value is not encrypted and plaintext is rejected.` |
| `InvalidKeyRing` | `CIPHER_INVALID_KEY_RING` | `Invalid encryption key ring: {reason}.` |
| `InvalidPadding` | `CIPHER_INVALID_PADDING` | `Invalid padding bucket: must be a power of two from 16 to 65536.` |
| `InvalidContext` | `CIPHER_INVALID_CONTEXT` | `Invalid cipher context domain.` |

## Testing module and contract suite

Feature `testing` adds `pawells_config::credentials::testing`, the provider contract every provider proves.

```rust
pub trait CredentialProviderFactory {
    /// A fresh, empty provider for one case; `case` is the case name.
    fn create<'a>(&'a self, case: &'a str) -> CredentialFuture<'a, Arc<dyn CredentialProvider>>;
}

#[derive(Clone, Copy)]                                    // Debug prints the name
pub struct ContractCase { pub name: &'static str, /* private body */ }

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContractFailure { pub case: &'static str, pub detail: String }   // Display: "case: detail"
impl ContractFailure { pub fn new(case: &'static str, detail: impl Into<String>) -> Self; }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum HarnessError { PollBudgetExhausted { polls: usize } }   // "future still pending after {polls} polls"

pub const MAX_POLLS: usize = 100_000;

pub fn provider_cases() -> Vec<ContractCase>;
pub async fn run_provider_contract(factory: &dyn CredentialProviderFactory) -> Vec<ContractFailure>;   // empty means pass
pub async fn run_provider_case(factory: &dyn CredentialProviderFactory, name: &str) -> Result<(), ContractFailure>;
pub fn block_on<F: Future>(future: F) -> Result<F::Output, HarnessError>;
```

- Runner-agnostic: the suite returns values and never panics. A provider's test asserts `failures.is_empty()` and prints them. `run_provider_contract` gives each case its own fresh provider from the factory; the provider is dropped, not closed. A factory that cannot create a provider fails the case with a detail naming the error code, so nothing passes vacuously. An unknown case name given to `run_provider_case` is a failure named `unknown_case`.
- `block_on` polls with `Waker::noop()` at most `MAX_POLLS` (100,000) times, back to back, and yields `PollBudgetExhausted` for a future that stays pending. It suits only futures that complete without an external wakeup, such as in-memory or synchronous-backed providers; a future that waits on I/O, a timer or another thread can exhaust the budget or pass depending on timing, so such a provider runs the suite on a real executor.
- `ContractFailure` is `#[non_exhaustive]`: read its public fields, build one with `ContractFailure::new`.
- Failure details name operations and error codes only; they never contain a stored value, a key or provider error text.
- `provider_cases()` returns 58 cases with unique names, in this order: the crud file (`key_`, `crud_`, `value_`), then the list file (`list_`, `namespaced_`).
  - `key_` (10): `key_empty`, `key_nul`, `key_too_long`, `key_max_length_accepted`, `key_length_counts_bytes`, `key_slash`, `key_backslash`, `key_dot_segments`, `key_non_ascii`, `key_spaces`. The three length cases take the limit from the provider's `max_key_bytes()` (a value outside 1..=`MAX_KEY_BYTES` fails them): `key_too_long` rejects one byte over it and over `MAX_KEY_BYTES`, `key_max_length_accepted` round-trips a key of exactly that length and `key_length_counts_bytes` round-trips that many bytes of two-byte scalars (plus one ASCII byte for an odd limit) and rejects one byte more.
  - `crud_` (19): `crud_set_then_get`, `crud_overwrite`, `crud_delete_then_get_not_found`, `crud_delete_idempotent`, `crud_delete_never_set`, `crud_set_after_delete`, `crud_exists`, `crud_not_found_shape`, `crud_keys_are_independent`, and the five conditional-write cases `crud_cas_equal_value_succeeds`, `crud_cas_changed_value_conflicts`, `crud_cas_absent_key_conflicts`, `crud_cas_invalid_key` and `crud_cas_unadvertised_is_not_supported`, and the five conditional-move cases `crud_move_set_if_absent_creates_or_conflicts`, `crud_move_delete_if_equals_removes`, `crud_move_delete_if_equals_conflicts`, `crud_move_invalid_key` and `crud_move_unadvertised_is_not_supported`. The first four run their checks only for a provider whose `supports_conditional_set` is true (equal value succeeds, changed value is the conflict error and writes nothing, absent key is the conflict error and creates nothing, invalid key is `InvalidKey`) and pass vacuously for any other; the fifth runs only for a provider that does not advertise it and requires the not-supported error and no write. The move cases follow the same shape on `supports_conditional_move`: `set_if_absent` creates a missing key and conflicts on an existing one (an empty value included) without overwriting; `delete_if_equals` removes an equal value only and conflicts on a different value or a missing key; both give `InvalidKey` for an invalid key; and a provider that does not advertise the move must answer the not-supported error from both and change nothing.
  - `value_` (8): `value_empty`, `value_long`, `value_unicode`, `value_whitespace`, `value_looks_like_key`, `value_secret_equality`, `value_debug_redacted`, `value_no_sentinel_in_error_output`.
  - `list_` (15): `list_empty_provider_lists_nothing`, `list_ascending_utf8_byte_order`, `list_prefix_excludes_near_misses`, `list_empty_and_absent_prefix_list_everything`, `list_char_max_prefix`, `list_limit_zero_is_empty`, `list_skip_past_the_end_is_empty`, `list_limit_larger_than_available`, `list_skip_and_limit_window`, `list_skip_and_limit_inside_a_prefix`, `list_short_page_means_the_end`, `list_pages_concatenate_to_the_whole`, `list_start_after_is_an_exclusive_cursor` (cursor on, between, before and past the keys, combined with prefix, skip and limit, and a cursor walk that lists every key once), `list_does_not_return_values`, `list_deleted_key_disappears`.
  - `namespaced_` (6): `namespaced_namespaces_are_isolated`, `namespaced_list_returns_bare_keys`, `namespaced_prefix_and_paging`, `namespaced_empty_bare_key_is_rejected`, `namespaced_dotted_bare_key_round_trips`, `namespaced_namespaces_nest`. These build their own `NamespacedCredentialStore` over the provider under test.
- The check "a wrapped provider returning a key outside the namespace makes `list` fail" is not a suite case: a suite cannot feed a broken provider into itself. It lives in the unit tests and in `tests/testing_contract.rs`.
- Cases assert nothing about timing, metadata such as timestamps, concurrency interleavings or ordering other than scalar-value order. Concurrency is covered by each provider's own tests.
- The harness helpers (`check`, `succeeds`, `expect_code`, `expect_error`, `require`, `key_set`, `seed`, `SEED_VALUE`) are crate-private; they are not part of the public API.
- A provider that needs a server builds its factory from an environment variable and skips (returns success with a printed notice) when it is unset, so the default test run needs no backend.

## Platforms and limitations

- Builds for `wasm32-unknown-unknown`. No clock, thread or entropy. Observable paths use `BTreeMap`, `Vec` and `String`.
- `SecretString`, `CredentialStoreError`, `ListOptions`, `MemoryCredentialProvider`, `NamespacedCredentialStore` and `CredentialStore` are `Send + Sync`; the futures are not.
- Zeroization is best effort and there is no memory locking.
- `PartialEq` on `SecretString` is not a guaranteed constant-time comparison.
- Paging has no snapshot isolation.
- The memory provider holds secrets in clear in process memory.
- There is no unregister on `CredentialStore`.

## Statistics

`CredentialStore::stats() -> CredentialStats` returns `Copy` counters.

- `CredentialStats` fields: `gets`, `sets`, `deletes`, `exists`, `lists`, `registrations` (each `OutcomeCounts { ok, error }`) and `errors_by_code: [u64; 12]`, aligned with `CredentialErrorCode::ALL` (`CredentialErrorCode::index` is the position).
- Counted: the registry's default-namespace shortcuts and `register_provider` / `register_provider_in`. A provider handle from `CredentialStore::provider` and a `NamespacedCredentialStore` call the provider directly and are not counted.
- Closed outcomes: `ok` and `error`. Closed error codes: the 12 `CredentialErrorCode` values (stable `as_str()` identifiers).
- Redaction: the snapshot is integers only. It never carries a key, namespace, label, value or error text; `tests/credentials_stats.rs` proves it with sentinel values.

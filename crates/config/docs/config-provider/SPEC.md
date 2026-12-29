# Credential configuration provider specification

Feature `credentials`. It builds on the [core](../core/SPEC.md) provider contracts and the [credential store](../credentials/SPEC.md).

## Purpose

`CredentialConfigProvider` stores configuration keys in a credential store: the config key `K` under the credential key `C` is the credential `C/K` of a wrapped `Arc<dyn CredentialProvider>`. It implements `LiveConfigProvider`, and `snapshot()` produces a synchronous `ConfigProvider` for boot-time registration.

## API

```rust
pub const PROVIDER_ID: &str = "credential-store";

pub fn validate_segment(segment: &str) -> Result<(), ProviderError>;

pub struct CredentialConfigProvider { /* name, Arc<dyn CredentialProvider>, credential key, allowlist */ }
impl CredentialConfigProvider {
    pub fn new(name: impl Into<String>, credentials: Arc<dyn CredentialProvider>,
               credential_key: impl Into<String>) -> Result<Self, ProviderError>;
    pub fn allow(&mut self, key: impl Into<String>) -> Result<&mut Self, ProviderError>;
    pub fn allow_keys<I, S>(&mut self, keys: I) -> Result<&mut Self, ProviderError> where I: IntoIterator<Item = S>, S: Into<String>;
    pub fn credential_key(&self) -> &str;
    pub fn is_allowed(&self, key: &str) -> bool;
    pub async fn snapshot(&self) -> Result<CredentialSnapshot, ProviderError>;
    pub fn stats(&self) -> ProviderStats;
}
impl LiveConfigProvider for CredentialConfigProvider { /* name, get, set */ }

pub struct CredentialSnapshot { /* name, BTreeMap<String, ConfigValue> */ }
impl CredentialSnapshot { pub fn len(&self) -> usize; pub fn is_empty(&self) -> bool; }
impl ConfigProvider for CredentialSnapshot { /* name, load, save */ }
```

```rust
pub const ERROR_KINDS: [&str; 6]; // decryption, invalid_key, io, serialization, unsupported, other
pub struct ProviderStats { /* read_hits, read_misses, read_errors, write_ok, write_errors,
                              snapshot_ok, snapshot_errors, errors_by_kind: [u64; 6] */ }
```

These items are reached as `pawells_config::credentials::<Item>`; `tests/credentials_api_surface.rs` pins the paths. `CredentialConfigProvider` implements `LiveConfigProvider` only and has no inherent `get` or `set`. Its futures are not `Send`; the provider itself is `Send + Sync`.

## Key-safety rule

`validate_segment` rejects an empty or whitespace-only segment, a segment containing `/`, `\` or a control character (`char::is_control`: C0, DEL and C1, so NUL, line breaks and the ESC of ANSI sequences), and the segment `..` exactly. The control-character rule keeps `ProviderError::InvalidKey { key }`, which echoes the segment, free of characters that could forge log lines. The credential store accepts any key that is non-empty, at most 1024 bytes and NUL-free (a documented non-goal), so this stricter rule belongs to the adapter. It is applied to the credential key in `new` and to every key in `allow` and `allow_keys`. A violation is `ProviderError::InvalidKey { key }` at configuration time, never at read time. Because neither part can contain `/`, `<credential key>/<config key>` is unambiguous.

Length: the storage key `<credential key>/<config key>` must be at most the key limit of the given credential provider, `CredentialProvider::max_key_bytes()`: 1024 bytes (`pawells_config::credentials::MAX_KEY_BYTES`) for a plain store, and that limit less the `<namespace>.` prefix for a `NamespacedCredentialStore`, so a namespace prefix counts. `new` rejects a credential key that leaves no room for a one-byte config key (longer than 1022 bytes for a plain store) as `InvalidKey { key: <credential key> }`; `allow` and `allow_keys` reject a config key whose storage key would exceed the limit as `InvalidKey { key: <config key> }`, so every allowlisted key builds a storage key the store accepts. `allow` and `allow_keys` take `&mut self` and return `&mut Self` on success; `allow_keys` validates every key before adding any, so the allowlist is unchanged when any key is rejected, and the caller keeps the provider.

## Provider name

`new` rejects an empty or whitespace-only name as `ProviderError::InvalidProviderName` (the name is not carried); it is checked before the credential key. Any other name is accepted as given.

## Reads

`get(key)`:

1. A key outside the allowlist is `Ok(None)` and the store is not called.
2. Otherwise `credentials.get("<credential key>/<key>")`. A value becomes `ConfigValue::String(text)`: the `SecretString` is exposed only here.
3. `CredentialStoreError::NotFound` is `Ok(None)`. Any other error is mapped by its `CredentialErrorCode` (see "Error mapping"). The credential-store error is dropped; no value is carried.

## Error mapping

| `CredentialErrorCode` | `ProviderError` |
|---|---|
| `Cipher` (a wrong key or a blob that does not authenticate) | `Decryption`, which carries nothing |
| `InvalidKey`, `NamespaceInvalid`, `KeyPrefixMismatch`, `ReservedKey` | `InvalidKey { key: "<credential key>/<config key>" }` |
| `NotFound` (writes only; a read maps it to `Ok(None)`) | `Backend { source_id: <credential key>, kind: NotFound }` |
| `SetContention` | `Backend { source_id: <credential key>, kind: WouldBlock }` |
| every other code | `Backend { source_id: <credential key>, kind: Other }` |

`ProviderError::Backend` is the non-path shape for a non-file backend: `source_id` is the credential key, never a file path, so no key is put in `Io.path`. The statistics kind `io` counts `Backend` as well as `Io`. `tests/credentials_provider.rs` and `tests/credentials_provider_snapshot.rs` check the rows.

## Writes

`set(write)`:

1. A key outside the allowlist is `ProviderError::Unsupported { provider: PROVIDER_ID }` with no store call.
2. The value is converted with `Text::from_config_value`: a string, integer (`Int`, `UInt`), finite float or boolean is stored as its text form; a list or `Null` is `ProviderError::Serialization` and nothing is written.
3. `credentials.set("<credential key>/<key>", &SecretString::new(text))`. Failures are mapped as in "Error mapping". `write.is_secret` does not change the behaviour: every value in a credential store is treated as secret.

## Snapshot

`snapshot()` reads every allowlisted key in ascending order, skips keys with no credential, and returns a `CredentialSnapshot`. It makes exactly one `CredentialProvider::get` per allowlisted key, one after another, with no batching (the trait has no batched read) and no call for a key outside the allowlist, so its time grows with the allowlist size times the store latency. It is meant for small allowlists and a single call at registration; a single value is read with the live `get`. `tests/credentials_provider_snapshot.rs` pins the calls and their order. Any failure other than a missing credential fails the whole call. The snapshot is plain data: `load` returns a copy of the map, `save` is `Unsupported`, `Debug` prints the name and the key count only. `CredentialSnapshot` does not implement `Clone`.

Plaintext copies: a read copies the secret into a plain `ConfigValue::String`, the snapshot holds those strings, and every `load` duplicates them into the returned map, because `ConfigProvider::load` returns an owned map. None of these copies is zeroized; `ConfigValue` has no secret-typed variant. There is no last-known-good cache.

## Errors

`ProviderError::InvalidKey`, `InvalidProviderName`, `Backend`, `Decryption`, `Serialization` and `Unsupported` only. Messages and `Debug` output never contain a value.

## Limitations

- Values are text. A credential is read as `ConfigValue::String`; list-valued configuration is out of scope.
- No cache and no retry; a store outage is an error.
- The exposed text and its `ConfigValue` copies are not zeroized.
- Encryption at rest belongs to the credential provider.
- Non-goals: a global registry, an executor, a timer, a logger dependency, secret rotation.

## Statistics

`CredentialConfigProvider::stats() -> ProviderStats` returns `Copy` counters.

- Counted: every live `get` (`read_hits` for a value, `read_misses` for an absent or not allowlisted key, `read_errors`), every live `set` (`write_ok`, `write_errors`) and every `snapshot()` call (`snapshot_ok`, `snapshot_errors`). A snapshot also counts one read per allowlisted key; a failed snapshot counts the failing read's kind once.
- Closed failure kinds, `ERROR_KINDS`: `decryption`, `invalid_key`, `io`, `serialization`, `unsupported`, `other`.
- Redaction: the snapshot is integers only. It never carries a config key, credential key, provider name, value or error text; `tests/credentials_provider_stats.rs` proves it with sentinel values.

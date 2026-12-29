# @pawells/config specification

The behaviour of the public API. The providers are specified in [docs/env.md](docs/env.md) and [docs/json.md](docs/json.md). The cases shared with the Rust crate are in `testdata/vectors/` at the repository root.

## Manager

```ts
new ConfigManager(options?: { strict?: boolean })                     // strict: true by default
Register(key, schema, defaultValue?, options?: { secret?: boolean }): void
Get<T>(key, source?: 'DEFAULT' | 'OVERRIDE'): T
Set(key, value, target: 'DEFAULT' | 'OVERRIDE' = 'OVERRIDE'): void
GetSchema(key): z.ZodType
IsSecret(key): boolean | undefined
Redact(): Record<string, unknown>
RegisterProvider(provider): Promise<void>
Save(provider, options?: { useCurrentValues?: boolean; path?: string }): Promise<void>
DiscardUnregistered(): number
SetStrict(strict): void
SetValidationWarningHandler(handler): void
Reset(): void
```

`globalConfig` is a shared instance. It has no access control: every module in the process can register keys and providers and override values.

## Tiers

A read without `source` returns the override, else the provider value, else the default. `Get` with a `source` reads that tier only. A registered key with no value in the tier throws `ConfigNotSetError`; an unregistered key throws `ConfigNotRegisteredError`.

## Registration

- A key name must not be empty or contain `=`, `#`, Unicode whitespace or a control character. Otherwise `Register`, and so `RegisterConfigSchema`, throws `ConfigError` with code `CONFIG_INVALID_KEY`.
- The default is `defaultValue`, else the default of the schema, else none. A default the schema rejects throws `ConfigValidationError`.
- Registering the same key with the same schema instance does nothing. Another schema instance throws `ConfigRegistrationError`.
- A key is secret when `options.secret` is true or any schema in the chain was marked with `Secret()`: parents, wrapped schemas, both sides of a pipe, union options and lazy targets. A mark inside the value makes the whole key secret: array and set elements, object fields and catchall, record and map keys and values, tuple items and rest, and both sides of an intersection. A schema with more than 10,000 parts, such as one that a recursive factory keeps building, counts as secret.
- Values a provider loaded before the key was registered are applied now, in provider order.

## Provider layering

- Loads run concurrently and apply in call order. A failed call changes nothing.
- A later provider wins per key. A provider that no longer supplies a key leaves the earlier value in place.
- Values of keys that are not registered are kept, one layer per provider name, until the key is registered or `DiscardUnregistered` or `Reset` is called. Registering a provider name again moves its layer to the top.
- A provider that keeps the original text of a value offers it when the schema rejects the type of the typed value, so a string key receives `123456` or `007` as written.

## Validation

With `strict` (the default), a rejected provider value throws `ConfigValidationError`. `RegisterProvider` applies nothing from that provider; `Register` leaves the key unregistered. With `strict` off, the value is skipped and the warning handler receives the key and provider name. `Set` and default values are always validated.

## Schema objects

`RegisterConfigSchema(name, z.object(...), manager = globalConfig)` registers each field as `NAME_FIELD`, with `NAME` the upper-cased name, and returns `{ name, Get, Set, Redact, IsSecret }` typed by the schema. Keys registered this way are saved under the section `NAME`. A mark on the object schema itself, as in `Secret(z.object(...))`, makes every field secret; a marked field leaves the other fields as they are.

## Save

`Save` hands every registered key to `provider.Save`. A provider without `Save` throws `ConfigProviderError` (`SAVE_UNSUPPORTED`).

- Template (default): default values only. A secret entry has no value.
- Snapshot (`useCurrentValues: true`): resolved values, secrets included, in clear text.

## Secrets

- `Redact` replaces secret values with `***`. `Get` returns the value.
- Errors name keys, providers and paths, never values. A validation error of a secret key has no `cause`; for other keys the `cause` is the Zod error.
- Values are held as ordinary JavaScript values in process memory; they cannot be wiped.
- `Get`, `Redact` and `Save` return copies of arrays, plain objects, `Date`, `Map` and `Set`. Other class instances are shared.

## Provider contract

```ts
interface ConfigProvider {
  readonly Name: string;
  Load(): Promise<Map<string, { value: unknown; text?: string }>>;
  Save?(entries: readonly SaveEntry[], options: { mode: 'template' | 'snapshot'; path?: string }): Promise<void>;
}
```

A provider must not persist a secret to untrusted storage.

## Errors

Every error extends `ConfigError` and has a `Code`. An invalid key name throws `ConfigError` itself, with `CONFIG_INVALID_KEY`.

| Class                      | `Code`                                                                                                                                                                                  |
| -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ConfigRegistrationError`  | `CONFIG_REGISTRATION_ERROR`                                                                                                                                                             |
| `ConfigNotSetError`        | `CONFIG_NOT_SET_ERROR`                                                                                                                                                                  |
| `ConfigNotRegisteredError` | `CONFIG_NOT_REGISTERED`                                                                                                                                                                 |
| `ConfigValidationError`    | `CONFIG_VALIDATION_ERROR`                                                                                                                                                               |
| `ConfigProviderError`      | `PATH_TRAVERSAL`, `SYMLINK_REJECTED`, `NOT_A_FILE`, `FILE_TOO_LARGE`, `NOT_FOUND`, `PARSE`, `KEY_COLLISION`, `UNSAFE_INTEGER`, `INVALID_KEY`, `INVALID_VALUE`, `SAVE_UNSUPPORTED`, `IO` |

## File rules

Both file providers apply these:

- An empty path or a `..` segment in the path as written is rejected.
- A symbolic link as the final component is rejected, for reads and writes. Links in parent directories are followed.
- Only a regular file of at most 10 MiB is read.
- A write goes to a new temporary file (mode `0600`) in the same directory, is synced and renamed over the target. Windows ignores the mode: the file inherits the access list of its directory.

Residual risks: another process that can write the directory can swap the file between the check and the open (platforms with `O_NOFOLLOW` still refuse a link), and a crash during a save can leave a temporary file that holds the saved values.

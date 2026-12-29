# Shared test vectors

The Rust crate and the npm package both run every file in `vectors/`. Change a
vector only together with both implementations.

Each file is an object with a `cases` array. Every case has a unique `name`.

## Values

A typed value is `{ "type", "value" }`:

| `type` | `value` |
|---|---|
| `string` | string |
| `int`, `uint`, `float` | the number as a string, so that no precision is lost |
| `bool` | boolean |
| `null` | absent |
| `string_list`, `bool_list` | array of strings or booleans |
| `int_list`, `float_list` | array of number strings |

TypeScript has one number type, so it compares `int`, `uint` and `float` as numbers.

A case may carry `ts`, an object that replaces members of the case for
TypeScript only. It is used for documented differences alone: unsafe integers,
and the text of integral or large floats.

## Files

| File | Case members |
|---|---|
| `dotenv-parse.json` | `input`: `.env` text; `result`: key to raw string |
| `dotenv-quote.json` | `value`: raw string; `quoted`: its quoted form |
| `env-typing.json` | `input`: variable text; `value`: typed value |
| `json-flatten.json` | `input`: file text; `result`: key to typed value, or `error`: `parse`, `key_collision` or `unsafe_integer` |
| `save.json` | `mode`: `template` or `snapshot`; `entries`; `env`: written `.env` text; `json`: written JSON text |
| `key-names.json` | `key`: a key name; `valid`: whether a key of that name can be declared |

A save entry is `{ key, section, field, value, secret, description? }`. A `value`
of `null` (not the typed value `null`) means that the entry has no value.

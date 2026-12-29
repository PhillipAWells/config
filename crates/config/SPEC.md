# pawells-config specification

Typed, layered configuration with pluggable providers.

| Feature | Enables | Dependencies | Specification |
|---|---|---|---|
| (always) | values, keys, errors, `ConfigManager`, `ConfigProvider`, `LiveConfigProvider`, `MemoryProvider` | `thiserror` | [core](docs/core/SPEC.md) |
| `env` | `pawells_config::env` | `serde_json` | [env](docs/env/SPEC.md) |
| `json` | `pawells_config::json` | `serde_json` | [json](docs/json/SPEC.md) |
| `global` | `pawells_config::global` | none | [core](docs/core/SPEC.md#global-default-feature-global) |
| `credentials` | `pawells_config::credentials` | `zeroize` | [credential store](docs/credentials/SPEC.md), [configuration provider](docs/config-provider/SPEC.md) |
| `testing` | `pawells_config::credentials::testing` (implies `credentials`) | none | [credential store](docs/credentials/SPEC.md#testing-module-and-contract-suite) |

No feature is enabled by default. Features are additive and each builds alone, on native targets and on `wasm32-unknown-unknown`; on wasm32 the file operations fail at run time. The crate forbids unsafe code.

The crate root declares the public modules and re-exports nothing, so every public item has exactly one path.

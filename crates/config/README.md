# pawells-config

Typed, layered configuration with pluggable providers. The TypeScript counterpart is [`@pawells/config`](https://github.com/PhillipAWells/config/blob/main/packages/config/README.md).

## Installation

The crate is published to a public Cargo registry, not to crates.io. Add the registry to your project; it needs no token, in CI either:

```toml
# .cargo/config.toml
[registries.pawells]
index = "sparse+https://cargo-registry.pragma-once.net/"
```

Then add the crate, name the features you need and commit `Cargo.lock`:

```toml
[dependencies]
pawells-config = { version = "4.0.0-dev.1", registry = "pawells", features = ["env"] }
```

The requirement accepts later dev builds and releases of the same major version too. Cargo matches a pre-release only when the requirement names one.

| Feature | Adds |
|---|---|
| `env` | `EnvProvider`: environment variables and `.env` files |
| `json` | `JsonProvider`: JSON files |
| `global` | a process-wide default manager |
| `credentials` | a credential store and a configuration provider on it |
| `testing` | the contract suite for credential providers |

No feature is enabled by default.

## Usage

```rust
use pawells_config::key::ConfigKey;
use pawells_config::manager::ConfigManager;
use pawells_config::memory::MemoryProvider;
use pawells_config::value::ConfigValue;

# fn main() -> Result<(), pawells_config::error::ConfigError> {
let manager = ConfigManager::new();

let port: ConfigKey<i64> = ConfigKey::builder("APP_PORT").default_value(8080).build()?;
manager.register(&port)?;
manager.register_provider(&MemoryProvider::new("memory").with("APP_PORT", ConfigValue::Int(9090)))?;
assert_eq!(manager.get(&port)?, 9090);
# Ok(())
# }
```

A value resolves as override, then provider (the last registered wins), then default. A provider value that fails validation fails the call; `set_strict(false)` skips it instead. `EnvProvider` lets the process environment win over the `.env` file by default.

See [SPEC.md](SPEC.md) for the full behaviour.

## License

MIT. See [LICENSE](LICENSE).

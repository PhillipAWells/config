//! Pins the public paths: every public item is reached through its defining
//! module (`pawells_config::<module>::<Item>`), and the crate root re-exports
//! nothing.

use std::any::type_name;

#[test]
fn the_always_built_modules_hold_their_items() {
    let _ = type_name::<pawells_config::error::ConfigError>();
    let _ = type_name::<pawells_config::error::ProviderError>();
    let _ = type_name::<pawells_config::error::ValidationKind>();

    let _ = type_name::<pawells_config::key::ConfigKey<i64>>();
    let _ = type_name::<pawells_config::key::ConfigKeyBuilder<i64>>();
    let _ = type_name::<pawells_config::key::KeyId>();
    let _ = type_name::<pawells_config::key::Section>();
    fn takes_key_name<K: pawells_config::key::AsKeyName>(_: K) {}
    takes_key_name("APP_PORT");

    let _ = type_name::<dyn pawells_config::live::LiveConfigProvider>();
    let _ = type_name::<pawells_config::live::LiveFuture<'static, ()>>();
    let _ = type_name::<pawells_config::live::LiveWrite<'static>>();

    let _ = type_name::<pawells_config::manager::ConfigManager>();
    let _ = type_name::<pawells_config::manager::Tier>();
    let _ = type_name::<pawells_config::manager::Source>();

    let _ = type_name::<pawells_config::memory::MemoryProvider>();

    let _ = type_name::<dyn pawells_config::provider::ConfigProvider>();
    let _ = type_name::<pawells_config::provider::LoadedValue>();
    let _ = type_name::<pawells_config::provider::SaveEntry>();
    let _ = type_name::<pawells_config::provider::SaveEntryBuilder>();
    let _ = type_name::<pawells_config::provider::SaveMode>();
    let _ = type_name::<pawells_config::provider::ValidationWarning>();

    let _ = type_name::<pawells_config::value::ConfigValue>();
    let _ = type_name::<pawells_config::value::ValueError>();
    let _ = type_name::<pawells_config::value::LenientBool>();
    let _ = type_name::<pawells_config::value::Text>();
    fn convertible<
        T: pawells_config::value::FromConfigValue + pawells_config::value::IntoConfigValue,
    >() {
    }
    convertible::<i64>();
}

#[cfg(feature = "env")]
#[test]
fn the_env_module_holds_its_items() {
    let _ = type_name::<pawells_config::env::EnvPrecedence>();
    let _ = type_name::<pawells_config::env::EnvProvider>();
    let _ = type_name::<pawells_config::env::EnvSource>();
    let _: fn(&str) -> std::collections::BTreeMap<String, String> =
        pawells_config::env::parse_dotenv;
    let _: fn(&str) -> String = pawells_config::env::quote_dotenv_value;
    let _: fn(&pawells_config::value::ConfigValue) -> String = pawells_config::env::serialize_value;
}

#[cfg(feature = "json")]
#[test]
fn the_json_module_holds_its_items() {
    let _ = type_name::<pawells_config::json::JsonProvider>();
}

#[cfg(feature = "global")]
#[test]
fn the_global_module_holds_its_items() {
    let _: fn() -> &'static pawells_config::manager::ConfigManager =
        pawells_config::global::manager;
}

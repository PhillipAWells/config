//! Reads the shared vectors in `testdata/vectors`.

use pawells_config::value::ConfigValue;
use serde_json::Value;

/// The cases of one vector file.
pub fn cases(file: &str) -> Vec<Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/vectors")
        .join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    document["cases"].as_array().unwrap().clone()
}

/// A string member of a case.
pub fn str_of<'a>(value: &'a Value, member: &str) -> &'a str {
    value[member]
        .as_str()
        .unwrap_or_else(|| panic!("{member} is not a string in {value}"))
}

/// The `ConfigValue` a typed value `{ "type", "value" }` describes.
pub fn typed(value: &Value) -> ConfigValue {
    let items = || value["value"].as_array().unwrap().iter();
    let number = |item: &Value| item.as_str().unwrap().to_owned();
    match str_of(value, "type") {
        "null" => ConfigValue::Null,
        "string" => ConfigValue::String(str_of(value, "value").to_owned()),
        "int" => ConfigValue::Int(str_of(value, "value").parse().unwrap()),
        "uint" => ConfigValue::UInt(str_of(value, "value").parse().unwrap()),
        "float" => ConfigValue::Float(str_of(value, "value").parse().unwrap()),
        "bool" => ConfigValue::Bool(value["value"].as_bool().unwrap()),
        "string_list" => ConfigValue::StringList(items().map(number).collect()),
        "int_list" => ConfigValue::IntList(items().map(|i| number(i).parse().unwrap()).collect()),
        "float_list" => {
            ConfigValue::FloatList(items().map(|i| number(i).parse().unwrap()).collect())
        }
        "bool_list" => ConfigValue::BoolList(items().map(|i| i.as_bool().unwrap()).collect()),
        other => panic!("unknown value type {other}"),
    }
}

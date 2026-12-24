//! Reading required fields and validating the artifact schema.

use super::*;

/// `KeyError`-style lookup: Python indexes (`artifact["repo"]`) crash on
/// missing keys; the port surfaces the same condition as a command error.
pub(in crate::onboarding) fn req<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value.get(key).ok_or_else(|| format!("KeyError: '{key}'"))
}

pub fn validate_onboarding_schema(artifact: &Value) -> Result<(), String> {
    match artifact.get("schema_version").and_then(Value::as_str) {
        Some(ONBOARDING_SCHEMA_V1 | ONBOARDING_SCHEMA_V2) => Ok(()),
        Some(schema) => Err(format!(
            "unsupported onboarding schema {schema:?}; expected {ONBOARDING_SCHEMA_V1:?} or {ONBOARDING_SCHEMA_V2:?}"
        )),
        None => Err("onboarding artifact missing string field 'schema_version'".into()),
    }
}

pub(in crate::onboarding) fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

pub(in crate::onboarding) fn str_list(items: &[&str]) -> Value {
    Value::Array(items.iter().map(|s| Value::str(*s)).collect())
}

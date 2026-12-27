//! Building canonical values.

use super::*;

pub(super) fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

pub(super) fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(|value| text(value)).collect())
}

pub(super) fn integer(value: usize) -> Value {
    // Budgets are bounded by GRAPH_IMPACT_MAX_BUDGET, far inside the
    // profile's safe integer range.
    Value::Integer(i64::try_from(value).expect("impact limits are small"))
}

pub(super) fn object(members: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let members = members
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    Value::Object(Object::new(members).expect("distinct keys"))
}

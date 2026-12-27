//! Building canonical values.

use super::*;

pub(super) fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

pub(super) fn int(value: u64) -> Value {
    Value::Integer(i64::try_from(value).expect("generation numbers are small"))
}

pub(super) fn object(members: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let members = members
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    Value::Object(Object::new(members).expect("distinct keys"))
}

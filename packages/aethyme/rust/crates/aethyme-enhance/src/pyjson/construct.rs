//! Constructors of [`Value`].

use super::*;

impl Value {
    pub fn object() -> Value {
        Value::Object(Vec::new())
    }

    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    pub fn int(n: i128) -> Value {
        Value::Int(n)
    }
}

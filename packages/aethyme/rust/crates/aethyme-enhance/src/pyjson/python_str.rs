//! Python's `str()` of a value or boolean.

use super::*;

impl Value {
    /// Python `str(value)` for f-string interpolation of scalars.
    /// Containers use a best-effort repr (only reachable through
    /// malformed overrides, where Python's own behavior is a crash or
    /// repr-ish text).
    pub fn py_str(&self) -> String {
        match self {
            Value::Null => "None".to_string(),
            Value::Bool(b) => py_bool(*b).to_string(),
            Value::Int(n) => n.to_string(),
            Value::BigInt(digits) => digits.clone(),
            Value::Float(f) => py_float_repr(*f),
            Value::Str(s) => s.clone(),
            Value::Array(_) | Value::Object(_) => dumps_compact(self),
        }
    }
}

/// Python `str(bool)`.
pub fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

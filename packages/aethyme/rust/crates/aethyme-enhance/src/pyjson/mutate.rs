//! Changing the members of an object.

use super::*;

impl Value {
    /// `dict[key] = value`: replace in place when present, append otherwise.
    pub fn set(&mut self, key: &str, value: Value) {
        let Value::Object(entries) = self else {
            *self = Value::Object(vec![(key.to_string(), value)]);
            return;
        };
        if let Some(slot) = entries.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            entries.push((key.to_string(), value));
        }
    }

    /// `dict.pop(key, None)`-ish removal (order of the rest preserved).
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let Value::Object(entries) = self else {
            return None;
        };
        let idx = entries.iter().position(|(k, _)| k == key)?;
        Some(entries.remove(idx).1)
    }
}

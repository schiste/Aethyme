//! Serde adapter for `arc_str`.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serializer};

pub fn serialize<S: Serializer>(value: &Arc<str>, ser: S) -> Result<S::Ok, S::Error> {
    ser.serialize_str(value)
}

pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Arc<str>, D::Error> {
    let s = String::deserialize(de)?;
    Ok(Arc::from(s.as_str()))
}

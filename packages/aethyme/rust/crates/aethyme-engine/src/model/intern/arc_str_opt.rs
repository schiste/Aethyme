//! Serde adapter for `arc_str_opt`.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serializer};

pub fn serialize<S: Serializer>(value: &Option<Arc<str>>, ser: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(s) => ser.serialize_some(s.as_ref()),
        None => ser.serialize_none(),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Arc<str>>, D::Error> {
    let opt: Option<String> = Option::deserialize(de)?;
    Ok(opt.map(|s| Arc::from(s.as_str())))
}

//! Decoding timestamp values and object keys.

use super::*;

impl<'de> serde::Deserialize<'de> for TimestampValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(JsonShape::Timestamp)
            .map(TimestampValue)
    }
}

/// An object key, decoded (escapes included) as `Value` decodes it: whether
/// it is `ts`.
pub(in super::super) struct TimestampKey(pub(in super::super) bool);

impl<'de> serde::Deserialize<'de> for TimestampKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // `Value` reads keys with `deserialize_str`/`deserialize_string`,
        // which `serde_json` forwards to its string parse with validation.
        deserializer
            .deserialize_str(TimestampKeyVisitor)
            .map(TimestampKey)
    }
}

pub(in super::super) struct TimestampKeyVisitor;

impl serde::de::Visitor<'_> for TimestampKeyVisitor {
    type Value = bool;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("an object key")
    }

    fn visit_str<E: serde::de::Error>(self, key: &str) -> Result<bool, E> {
        Ok(key == "ts")
    }
}

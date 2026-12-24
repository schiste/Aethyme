//! Conversions between interned and shared strings.

use super::*;

// ── PartialEq with str-shaped types in BOTH directions ──────────────────
impl PartialEq<str> for InternedStr {
    fn eq(&self, other: &str) -> bool {
        &**self == other
    }
}

impl PartialEq<&str> for InternedStr {
    fn eq(&self, other: &&str) -> bool {
        &**self == *other
    }
}

impl PartialEq<String> for InternedStr {
    fn eq(&self, other: &String) -> bool {
        &**self == other.as_str()
    }
}

impl<'de> serde::Deserialize<'de> for InternedStr {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let s = String::deserialize(de)?;
        Ok(Self(Arc::from(s.as_str())))
    }
}

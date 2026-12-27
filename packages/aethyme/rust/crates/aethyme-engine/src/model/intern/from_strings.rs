//! Conversions between interned and shared strings.

use super::*;

// ── From conversions (covers all common construction sites) ─────────────
impl From<&str> for InternedStr {
    fn from(s: &str) -> Self {
        Self(Arc::from(s))
    }
}

impl From<String> for InternedStr {
    fn from(s: String) -> Self {
        Self(Arc::from(s.as_str()))
    }
}

impl From<&String> for InternedStr {
    fn from(s: &String) -> Self {
        Self(Arc::from(s.as_str()))
    }
}

impl From<Arc<str>> for InternedStr {
    fn from(s: Arc<str>) -> Self {
        Self(s)
    }
}

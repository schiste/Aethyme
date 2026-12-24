//! Conversions between interned and shared strings.

use super::*;

impl From<&Arc<str>> for InternedStr {
    fn from(s: &Arc<str>) -> Self {
        Self(Arc::clone(s))
    }
}

impl From<&InternedStr> for InternedStr {
    fn from(s: &InternedStr) -> Self {
        s.clone()
    }
}

// Boundary conversions for code that holds owned `String` (e.g. Anchor,
// ScopeItem, FunctionFact). These allocate; prefer keeping data as
// `InternedStr` end-to-end where possible.
impl From<InternedStr> for String {
    fn from(s: InternedStr) -> Self {
        s.0.to_string()
    }
}

impl From<&InternedStr> for String {
    fn from(s: &InternedStr) -> Self {
        s.0.to_string()
    }
}

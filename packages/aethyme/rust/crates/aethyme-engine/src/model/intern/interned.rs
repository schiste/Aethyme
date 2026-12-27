//! Conversions between interned and shared strings.

use super::*;

impl InternedStr {
    pub fn new(s: impl Into<Arc<str>>) -> Self {
        Self(s.into())
    }

    /// Borrow the underlying `Arc<str>` (e.g. to share with another
    /// `InternedStr` or to push into a HashMap keyed on `Arc<str>`).
    pub fn as_arc(&self) -> &Arc<str> {
        &self.0
    }

    /// Borrow as `&str`. Provided so consumers don't need to write `&*x` or
    /// `x.as_ref()` — and so they don't accidentally hit the unstable
    /// `str::as_str` method via Deref.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Deref for InternedStr {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

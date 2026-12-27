//! Conversions between interned and shared strings.

use super::*;

impl ArcInterner {
    /// Number of unique strings interned so far.
    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }
}

// `ArcInterner` can return `InternedStr` directly when desired.
impl ArcInterner {
    pub fn intern_to(&mut self, value: &str) -> InternedStr {
        InternedStr::from(self.intern(value))
    }
}

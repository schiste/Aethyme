//! Conversions between interned and shared strings.

use super::*;

impl PartialEq<InternedStr> for str {
    fn eq(&self, other: &InternedStr) -> bool {
        self == &**other
    }
}

impl PartialEq<InternedStr> for &str {
    fn eq(&self, other: &InternedStr) -> bool {
        *self == &**other
    }
}

impl PartialEq<InternedStr> for String {
    fn eq(&self, other: &InternedStr) -> bool {
        self.as_str() == &**other
    }
}

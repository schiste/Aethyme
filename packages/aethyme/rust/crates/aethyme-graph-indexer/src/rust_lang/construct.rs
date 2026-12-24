//! Constructing a [`RustIndexer`].

use super::*;

impl RustIndexer {
    pub fn new() -> Self {
        RustIndexer
    }
}

impl Default for RustIndexer {
    fn default() -> Self {
        Self::new()
    }
}

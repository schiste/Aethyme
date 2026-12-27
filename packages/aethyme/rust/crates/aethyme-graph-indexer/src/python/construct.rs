//! Constructing a [`PythonIndexer`].

use super::*;

impl PythonIndexer {
    pub fn new() -> Self {
        PythonIndexer
    }
}

impl Default for PythonIndexer {
    fn default() -> Self {
        Self::new()
    }
}

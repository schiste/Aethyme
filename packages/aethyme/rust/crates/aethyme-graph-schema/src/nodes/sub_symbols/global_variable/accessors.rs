//! Field accessors of [`GlobalVariable`].

use super::GlobalVariable;
use crate::common::SourceRange;

impl GlobalVariable {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn type_str(&self) -> Option<&str> {
        self.type_str.as_deref()
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }
}

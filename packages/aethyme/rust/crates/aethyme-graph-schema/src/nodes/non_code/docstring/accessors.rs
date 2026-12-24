//! Field accessors of [`Docstring`].

use super::Docstring;
use crate::NodeId;
use crate::common::SourceRange;

impl Docstring {
    pub fn target_symbol_id(&self) -> &NodeId {
        &self.target_symbol_id
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }

    pub fn text_hash(&self) -> &str {
        &self.text_hash
    }
}

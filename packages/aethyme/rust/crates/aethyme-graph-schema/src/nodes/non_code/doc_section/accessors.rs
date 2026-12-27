//! Field accessors of [`DocSection`].

use super::DocSection;
use crate::NodeId;
use crate::common::SourceRange;

impl DocSection {
    pub fn enclosing_non_code_file_id(&self) -> &NodeId {
        &self.enclosing_non_code_file_id
    }

    pub fn heading(&self) -> &str {
        &self.heading
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }
}

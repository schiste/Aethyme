//! Field accessors of [`Statement`].

use super::Statement;
use crate::NodeId;
use crate::common::SourceRange;

impl Statement {
    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }

    pub fn kind_tag(&self) -> &str {
        &self.kind_tag
    }

    pub fn enclosing_callable_id(&self) -> &NodeId {
        &self.enclosing_callable_id
    }

    pub fn position_in_body(&self) -> u32 {
        self.position_in_body
    }
}

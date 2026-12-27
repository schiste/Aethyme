//! Field accessors of [`Expression`].

use super::Expression;
use crate::NodeId;
use crate::common::SourceRange;

impl Expression {
    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }

    pub fn kind_tag(&self) -> &str {
        &self.kind_tag
    }

    pub fn enclosing_statement_id(&self) -> &NodeId {
        &self.enclosing_statement_id
    }

    pub fn position_in_statement(&self) -> u32 {
        self.position_in_statement
    }
}

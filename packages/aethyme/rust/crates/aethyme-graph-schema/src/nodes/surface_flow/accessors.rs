//! Field accessors of [`SurfaceFlowNode`].

use super::SurfaceFlowNode;
use crate::SourceRange;

impl SurfaceFlowNode {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }
}

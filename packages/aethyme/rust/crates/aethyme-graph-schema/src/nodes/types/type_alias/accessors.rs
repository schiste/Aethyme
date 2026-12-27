//! Field accessors of [`TypeAlias`].

use super::TypeAlias;
use crate::common::{SourceRange, Visibility};

impl TypeAlias {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn target_type(&self) -> &str {
        &self.target_type
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }
}

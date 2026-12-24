//! Field accessors of [`Enum`].

use super::Enum;
use super::EnumVariant;
use crate::common::{SourceRange, Visibility};

impl Enum {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn variants(&self) -> &[EnumVariant] {
        &self.variants
    }

    pub fn source_range(&self) -> SourceRange {
        self.source_range
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }
}

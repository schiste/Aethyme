//! Cross-language marking.

use super::Edge;
use crate::attributes::BindingKind;

impl Edge {
    /// Builder: mark this as a cross-language edge.
    pub fn with_language_boundary(mut self, binding_kind: BindingKind) -> Self {
        self.language_boundary = true;
        self.binding_kind = Some(binding_kind);
        self
    }

    pub fn is_cross_language(&self) -> bool {
        self.language_boundary
    }

    pub fn binding_kind(&self) -> Option<BindingKind> {
        self.binding_kind
    }
}

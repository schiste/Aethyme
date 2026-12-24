//! What the edge asserts, and how it is known.

use super::Edge;
use crate::attributes::{Confidence, Source};
use crate::edge_struct::EdgeAttributes;
use crate::edges::EdgeKind;

impl Edge {
    /// The canonical edge kind, derived from `attributes`.
    pub fn kind(&self) -> EdgeKind {
        self.attributes.kind()
    }

    pub fn confidence(&self) -> Confidence {
        self.confidence
    }

    pub fn source(&self) -> Source {
        self.source
    }

    pub fn attributes(&self) -> &EdgeAttributes {
        &self.attributes
    }
}

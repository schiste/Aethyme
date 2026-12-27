//! Field accessors of [`UnresolvedSymbol`].

use super::UnresolvedSymbol;
use crate::{NodeId, NodeKind};

impl UnresolvedSymbol {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn expected_kind(&self) -> Option<NodeKind> {
        self.expected_kind
    }

    pub fn referenced_from_id(&self) -> &NodeId {
        &self.referenced_from_id
    }
}

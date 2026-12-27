//! Field accessors of [`Field`].

use super::Field;
use crate::NodeId;
use crate::common::Visibility;

impl Field {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn type_str(&self) -> &str {
        &self.type_str
    }

    pub fn enclosing_type_id(&self) -> &NodeId {
        &self.enclosing_type_id
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }
}

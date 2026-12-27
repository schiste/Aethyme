//! Field accessors of [`Parameter`].

use super::Parameter;
use crate::NodeId;

impl Parameter {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn type_str(&self) -> Option<&str> {
        self.type_str.as_deref()
    }

    pub fn position(&self) -> u16 {
        self.position
    }

    pub fn enclosing_callable_id(&self) -> &NodeId {
        &self.enclosing_callable_id
    }
}

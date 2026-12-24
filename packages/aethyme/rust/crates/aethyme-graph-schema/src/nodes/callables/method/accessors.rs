//! Field accessors of [`Method`].

use super::Method;
use crate::NodeId;

impl Method {
    pub fn receiver_type(&self) -> &NodeId {
        &self.receiver_type
    }

    pub fn is_static(&self) -> bool {
        self.is_static
    }

    pub fn is_virtual(&self) -> bool {
        self.is_virtual
    }
}

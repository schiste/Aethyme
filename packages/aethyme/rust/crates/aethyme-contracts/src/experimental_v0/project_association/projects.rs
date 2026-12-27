//! The two projects an association names.

use super::*;

impl ProjectAssociationDescriptor {
    pub fn local_project_key(&self) -> &str {
        &self.local_project_key
    }

    pub fn peer_project_key(&self) -> &str {
        &self.peer_project_key
    }

    pub fn local_project_id(&self) -> &ProjectId {
        &self.local_project_id
    }

    pub fn peer_project_id(&self) -> &ProjectId {
        &self.peer_project_id
    }
}

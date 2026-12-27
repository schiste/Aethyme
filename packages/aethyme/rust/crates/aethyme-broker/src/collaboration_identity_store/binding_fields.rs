//! Accessors of an approved project binding.

use super::*;

impl ApprovedProjectBinding {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn descriptor(&self) -> &ProjectDescriptor {
        &self.descriptor
    }

    pub fn descriptor_record_id(&self) -> &RecordId {
        &self.descriptor_record_id
    }

    pub fn descriptor_object(&self) -> ObjectDigest {
        self.descriptor_object
    }
}

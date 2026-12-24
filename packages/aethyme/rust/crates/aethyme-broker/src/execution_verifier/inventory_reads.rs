//! Reading an assertion inventory.

use super::*;

impl AssertionInventory {
    pub fn id(&self) -> RecordId {
        self.record.id()
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        self.record.canonical_bytes()
    }

    pub fn cases(&self) -> &[AssertionCase] {
        &self.cases
    }
}

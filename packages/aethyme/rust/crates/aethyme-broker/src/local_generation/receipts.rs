//! What a prepared generation exposes.

use super::*;

impl PreparedGeneration {
    pub fn id(&self) -> &RecordId {
        &self.id
    }

    pub fn receipt(&self) -> &RecordId {
        &self.receipt
    }

    pub fn intent(&self) -> &IntentSpec {
        &self.intent
    }

    pub fn mapping(&self) -> &PreparedSpec {
        &self.mapping
    }
}

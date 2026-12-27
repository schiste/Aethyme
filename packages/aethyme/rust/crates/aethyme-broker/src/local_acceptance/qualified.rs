//! What a qualified acceptance exposes.

use super::*;

impl QualifiedAcceptance<'_> {
    pub fn id(&self) -> &RecordId {
        &self.id
    }

    pub fn receipt(&self) -> &AcceptanceReceipt {
        &self.receipt
    }

    pub fn expires_ms(&self) -> i64 {
        self.evidence.expires_ms()
    }
}

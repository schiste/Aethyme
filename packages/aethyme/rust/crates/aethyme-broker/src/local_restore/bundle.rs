//! What a verified bundle exposes.

use super::*;

impl VerifiedBundle {
    pub fn digest(&self) -> &ObjectDigest {
        &self.digest
    }

    pub fn scope(&self) -> &Scope {
        &self.header.scope
    }

    pub fn limitations(&self) -> &[String] {
        &self.header.limitations
    }
}

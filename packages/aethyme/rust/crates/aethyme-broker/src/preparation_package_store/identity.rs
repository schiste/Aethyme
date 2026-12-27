//! Runtime identities and their probes.

use super::*;

impl RuntimeIdentity {
    /// Whether `other` resolves the same executable (path, size, mtime).
    pub(crate) fn same_executable(&self, other: &Self) -> bool {
        self.executable == other.executable
            && self.size == other.size
            && self.modified_ns == other.modified_ns
    }

    pub(crate) fn verified(&self) -> bool {
        self.runtime_identity == Some(RuntimeIdentityState::Verified) && self.probe_sha256.is_some()
    }
}

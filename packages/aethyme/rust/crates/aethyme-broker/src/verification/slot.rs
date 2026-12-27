//! The exact-tree verification slot.

use super::*;

/// One repository-scoped checkout serialized by an advisory file lock.
///
/// A stable path lets build tools reuse safe path-sensitive fingerprints.
/// Callers choose a distinct namespace when their verification lifetimes must
/// not contend with one another.
/// The file lock covers checkout materialization, gate execution, and cleanup.
pub(crate) struct ExactTreeVerificationSlot {
    pub(super) repository_root: PathBuf,
    pub(super) path: PathBuf,
    pub(super) _lock: ExclusiveFileLock,
}

pub(super) fn cleanup_path_identity(path: &Path) -> Result<PathBuf, BrokerOpError> {
    crate::broker::lifecycle::canonical_prefix(path).map_err(|reason| {
        BrokerError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, reason),
        }
        .into()
    })
}

impl Drop for ExactTreeVerificationSlot {
    fn drop(&mut self) {
        self.cleanup();
    }
}

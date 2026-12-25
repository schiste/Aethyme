//! Comparing registered directory identities.

use super::*;

impl DirectoryIdentity {
    /// Stable registry identity uses the volume UUID and inode when both
    /// observations carry a UUID. A legacy record can upgrade in the normal
    /// locked admission path only when its saved mount-scoped fields and inode
    /// still match the live observation exactly.
    pub(super) fn same_registered_object(&self, current: &Self) -> bool {
        if self.inode != current.inode {
            return false;
        }
        match (self.volume_uuid, current.volume_uuid) {
            (Some(saved), Some(actual)) => saved == actual,
            (None, _) => self.device == current.device && self.filesystem == current.filesystem,
            _ => false,
        }
    }

    /// A missing path can be tied to a mounted volume through its existing
    /// ancestor, so compare only the volume-level identity here.
    pub(super) fn same_registered_filesystem(&self, current: &Self) -> bool {
        match (self.volume_uuid, current.volume_uuid) {
            (Some(saved), Some(actual)) => saved == actual,
            (None, _) => self.device == current.device && self.filesystem == current.filesystem,
            _ => false,
        }
    }
}

pub(super) fn same_optional_registered_object(
    saved: Option<&DirectoryIdentity>,
    current: Option<&DirectoryIdentity>,
) -> bool {
    match (saved, current) {
        (Some(saved), Some(current)) => saved.same_registered_object(current),
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn legacy_uuid_recovery_needed(
    saved: Option<&DirectoryIdentity>,
    current: Option<&DirectoryIdentity>,
) -> bool {
    matches!((saved, current), (Some(saved), Some(current))
        if saved.volume_uuid.is_none()
            && current.volume_uuid.is_some()
            && (saved.device != current.device || saved.filesystem != current.filesystem))
}

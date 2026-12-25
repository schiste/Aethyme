//! The stable volume identity, and the hint for legacy markers.

use super::*;

/// What a user can do about markers listed through
/// [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`]. Reconciliation removes such a
/// marker only when a spawn or registry record saw its old device numbers;
/// one it retains for lack of that record is left to a manual decision.
pub(crate) fn legacy_marker_review_hint(session_id: i64) -> String {
    format!(
        "`aethyme broker gc artifact-use reconcile plan {session_id}` removes such a marker only \
         when a spawn or registry record saw its old device numbers; a marker it retains for \
         lack of that record stays until you confirm its producer process is gone and delete \
         the marker file under `.aethyme/run/artifact-use/` by hand"
    )
}

#[cfg(target_os = "macos")]
pub(super) fn capture_stable_volume_uuid(
    path: &Path,
    identity: &DirectoryIdentity,
) -> Option<[u8; 16]> {
    let uuid = crate::worktree_registry::stable_volume_uuid_for_object(
        path,
        identity.device,
        identity.inode,
    )
    .ok()?;
    stable_volume_uuid_is_nonzero(&uuid).then_some(uuid)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn capture_stable_volume_uuid(
    _path: &Path,
    _identity: &DirectoryIdentity,
) -> Option<[u8; 16]> {
    None
}

pub(super) fn stable_volume_uuid_is_nonzero(uuid: &[u8; 16]) -> bool {
    uuid.iter().any(|byte| *byte != 0)
}

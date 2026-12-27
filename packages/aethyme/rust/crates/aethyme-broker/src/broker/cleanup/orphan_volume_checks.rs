//! Matching an orphan proof against the volume it is on.

use super::*;

/// Whether the live object at `path`, observed as `live` (device, inode),
/// is on the volume a finish recovery proof recorded for it.
///
/// A recorded volume UUID is compared whenever today's UUID of this exact
/// object can be read, as [`crate::events::SpawnedWorktreeInstanceWitness::compare_checkout_identity`]
/// does: a different UUID refuses even under the same device number. With
/// equal device numbers and no UUID readable today, the exact device match
/// this check always made still holds. Other device numbers match only when
/// the proof recorded a UUID and today's UUID equals it; `reproof` then names
/// [`crate::auto_cleanup::OWNERSHIP_REPROOF_VOLUME_UUID`]. A proof saved
/// without UUIDs is refused: Git no longer registers an orphan, so the
/// registration half of the shared ownership re-proof cannot be made.
/// Platforms without a stable volume identifier refuse as before.
///
/// Known limit: a byte-for-byte clone of the volume carries the same UUID
/// and inode numbers, so it cannot be told apart here. The orphan removal
/// that follows is bounded by content: it deletes only entries the proof's
/// tracked tree, recorded `.git` pointer and disposable ignored prefixes
/// account for, re-checks the root generation before each pass, and
/// preserves anything else, so such a clone loses only what the session
/// already represented on a delivery target.
#[cfg(unix)]
pub(super) fn orphan_object_volume_matches(
    path: &Path,
    live: (u64, u64),
    saved_device: u64,
    saved_uuid: Option<[u8; 16]>,
    lane: crate::auto_cleanup::OwnershipReproofLane,
    reproof: &mut Option<&'static str>,
) -> bool {
    let refuse = |reason: &str| {
        lane.record_refused(reason);
        false
    };
    let observed = saved_uuid
        .and_then(|_| crate::volume_identity::volume_identity(path, live.0, live.1).uuid());
    if live.0 == saved_device {
        return match (saved_uuid, observed) {
            (Some(saved), Some(observed)) if saved != observed => {
                refuse(crate::events::IDENTITY_VOLUME_UUID_DIFFERS)
            }
            _ => true,
        };
    }
    let Some(saved_uuid) = saved_uuid else {
        return refuse(crate::auto_cleanup::REPROOF_ORPHAN_LEGACY_PROOF);
    };
    match observed {
        Some(observed) if observed == saved_uuid => {
            *reproof = Some(crate::auto_cleanup::OWNERSHIP_REPROOF_VOLUME_UUID);
            true
        }
        Some(_) => refuse(crate::events::IDENTITY_VOLUME_UUID_DIFFERS),
        None => refuse(crate::events::IDENTITY_VOLUME_UUID_UNAVAILABLE),
    }
}

/// Rewrite a volume-UUID re-proven orphan proof's root and `.git` pointer
/// devices to today's numbers of the same objects, so the removal's fd-level
/// checks compare against the live mount. Each object must keep its inode
/// and its recorded volume UUID.
///
/// This is a recheck of the decision the orphan proof already counted in the
/// `Finish` lane, so it counts nothing: a refusal here surfaces as the
/// cleanup's error, not as a second re-proof decision.
#[cfg(unix)]
pub(super) fn rebind_orphan_proof_devices(
    proof: &mut crate::events::FinishCleanupRecoveryProof,
    worktree_path: &Path,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;

    let uuids = proof
        .volume_uuids
        .clone()
        .ok_or_else(|| "the proof records no volume UUIDs".to_string())?;
    let mut reproof = None;
    let root = std::fs::symlink_metadata(worktree_path)
        .map_err(|error| format!("cannot inspect the orphan root: {error}"))?;
    if root.file_type().is_symlink()
        || !root.is_dir()
        || root.ino() != proof.worktree_inode
        || !orphan_object_volume_matches(
            worktree_path,
            (root.dev(), root.ino()),
            proof.worktree_device,
            Some(uuids.worktree),
            crate::auto_cleanup::OwnershipReproofLane::Quiet,
            &mut reproof,
        )
    {
        return Err("the orphan root is not the recorded object".into());
    }
    proof.worktree_device = root.dev();
    let pointer_path = worktree_path.join(".git");
    match std::fs::symlink_metadata(&pointer_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect the .git pointer: {error}")),
        Ok(pointer) => {
            if pointer.file_type().is_symlink()
                || !pointer.is_file()
                || pointer.ino() != proof.git_pointer_inode
                || !orphan_object_volume_matches(
                    &pointer_path,
                    (pointer.dev(), pointer.ino()),
                    proof.git_pointer_device,
                    Some(uuids.git_pointer),
                    crate::auto_cleanup::OwnershipReproofLane::Quiet,
                    &mut reproof,
                )
            {
                return Err("the .git pointer is not the recorded object".into());
            }
            proof.git_pointer_device = pointer.dev();
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn rebind_orphan_proof_devices(
    _proof: &mut crate::events::FinishCleanupRecoveryProof,
    _worktree_path: &Path,
) -> Result<(), String> {
    Err("this platform cannot re-prove an orphan's volume identity".into())
}

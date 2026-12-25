//! Identity and ownership of recovery files.

use super::*;

#[cfg(unix)]
pub(super) fn recovery_artifact_identity(metadata: &Metadata) -> RecoveryArtifactIdentity {
    use std::os::unix::fs::MetadataExt;
    RecoveryArtifactIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        owner: metadata.uid(),
        mode: metadata.mode() & 0o7777,
        links: metadata.nlink(),
        bytes: metadata.len(),
    }
}

pub(super) fn same_recovery_artifact_object(
    left: &RecoveryArtifactIdentity,
    right: &RecoveryArtifactIdentity,
) -> bool {
    left.device == right.device
        && left.inode == right.inode
        && left.owner == right.owner
        && left.mode == right.mode
        && left.links == right.links
}

#[cfg(not(unix))]
pub(super) fn recovery_artifact_identity(metadata: &Metadata) -> RecoveryArtifactIdentity {
    RecoveryArtifactIdentity {
        device: 0,
        inode: 0,
        owner: 0,
        mode: 0,
        links: 0,
        bytes: metadata.len(),
    }
}

#[cfg(unix)]
pub(super) fn effective_user_id() -> libc::uid_t {
    // SAFETY: geteuid takes no pointers and only returns the calling process'
    // effective user ID.
    unsafe { libc::geteuid() }
}

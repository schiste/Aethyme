//! The kind and path of an entry, and the Git pointer of a proof.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn mode_has_type(mode: u32, expected: libc::mode_t) -> bool {
    u64::from(mode) & u64::from(libc::S_IFMT) == u64::from(expected)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn orphan_kind(mode: u32) -> OrphanResidueKind {
    if mode_has_type(mode, libc::S_IFDIR) {
        OrphanResidueKind::Directory
    } else if mode_has_type(mode, libc::S_IFREG) {
        OrphanResidueKind::RegularFile
    } else if mode_has_type(mode, libc::S_IFLNK) {
        OrphanResidueKind::Symlink
    } else {
        OrphanResidueKind::Special
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn relative_orphan_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn git_pointer_matches_proof(
    bytes: &[u8],
    proof: &crate::events::FinishCleanupRecoveryProof,
) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(pointed) = text
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
    else {
        return false;
    };
    let pointed = PathBuf::from(pointed);
    let pointed = if pointed.is_absolute() {
        pointed
    } else {
        Path::new(&proof.worktree_path).join(pointed)
    };
    let Some(parent) = pointed
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
    else {
        return false;
    };
    pointed
        .file_name()
        .is_some_and(|name| parent.join(name) == Path::new(&proof.git_admin_path))
}

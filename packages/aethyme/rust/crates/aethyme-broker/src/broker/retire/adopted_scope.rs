//! The identity proof an adopted checkout is moved into the trash on.
//!
//! A spawned session's checkout is the broker's own: its row says the broker
//! made it. An adopted one was made by somebody else, so its row proves
//! nothing about who may delete the folder. What stands in for it is what the
//! judgement read from disk: the folder is a direct child of a pool whose
//! marker names this repository, Git's registration and the folder name each
//! other, and both are the very inodes judged. The move accepts an adopted
//! checkout only inside [`AdoptedMoveScope`], and only while that identity is
//! read again unchanged under the lifecycle claim. A reviewed
//! `finish cleanup resolve` admits one the same way, once its recovery archive
//! is verified and its plan was made again under that claim.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

thread_local! {
    static ADMITTED: std::cell::RefCell<Option<(i64, AdoptedIdentity)>> =
        const { std::cell::RefCell::new(None) };
}

/// The folder and its Git registration, by device and inode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::broker) struct AdoptedIdentity {
    folder: (PathBuf, u64, u64),
    registration: (PathBuf, u64, u64),
}

impl AdoptedIdentity {
    /// Read the identity of `worktree`; an error when Git does not list it,
    /// or the registration and the folder do not name each other.
    pub(in crate::broker) fn read(
        repo: &crate::git::GitRepo,
        common_dir: &Path,
        worktree: &Path,
    ) -> Result<Self, String> {
        let registration = crate::checkout_trash::registration_of(repo, common_dir, worktree)?;
        let inode = |path: &Path| {
            std::fs::symlink_metadata(path)
                .map_err(|error| format!("cannot inspect {}: {error}", path.display()))
                .and_then(|metadata| {
                    if metadata.is_dir() {
                        Ok((path.to_path_buf(), metadata.dev(), metadata.ino()))
                    } else {
                        Err(format!("{} is not a real directory", path.display()))
                    }
                })
        };
        Ok(Self {
            folder: inode(worktree)?,
            registration: inode(&registration)?,
        })
    }
}

/// Lets the move into the trash accept `session_id`'s adopted checkout while
/// it is still the one judged, until dropped.
pub(in crate::broker) struct AdoptedMoveScope(Option<(i64, AdoptedIdentity)>);

impl AdoptedMoveScope {
    pub(in crate::broker) fn enter(session_id: i64, identity: AdoptedIdentity) -> Self {
        Self(ADMITTED.with(|cell| cell.replace(Some((session_id, identity)))))
    }
}

impl Drop for AdoptedMoveScope {
    fn drop(&mut self) {
        ADMITTED.with(|cell| cell.replace(self.0.take()));
    }
}

/// Whether the retirement judgement or verified archive on this thread admitted `session_id`'s
/// adopted checkout at `worktree`, and it is still the same folder and
/// registration.
pub(in crate::broker) fn adopted_move_admitted(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    session_id: i64,
    worktree: &Path,
) -> bool {
    let Some((admitted, judged)) = ADMITTED.with(|cell| cell.borrow().clone()) else {
        return false;
    };
    if admitted != session_id {
        return false;
    }
    let same =
        AdoptedIdentity::read(repo, common_dir, worktree).is_ok_and(|current| current == judged);
    if !same {
        crate::phase_telemetry::add(
            "checkout_retirement_adopted_identity_changed",
            std::time::Duration::ZERO,
        );
    }
    same
}

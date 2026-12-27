//! What looking up a recovery archive finds.

use super::*;

/// The recovery archive of a session, as far as it can be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ArchiveLookup {
    Found(PathBuf),
    /// Every place an archive may be in was read and holds none, and every
    /// archive named for the session is proven gone.
    NoneProven,
    Unknown(UnknownArchive),
}

/// Why it cannot be told, and what makes it tellable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnknownArchive {
    pub(crate) reason: String,
    pub(crate) next: String,
}

impl UnknownArchive {
    pub(super) fn new(reason: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            next: next.into(),
        }
    }

    pub(super) fn unreachable(reason: impl Into<String>) -> Self {
        Self::new(
            reason,
            "Make the volume or directory it is on available and readable",
        )
    }

    /// An archive directory cannot be resolved, with the worktree-root
    /// binding in `state`.
    pub(in super::super) fn unresolved_roots(
        state: Option<RepositoryWorktreeBindingState>,
    ) -> Self {
        let reason = "a directory its archive may be in cannot be resolved";
        match state {
            Some(
                RepositoryWorktreeBindingState::FreshReserved
                | RepositoryWorktreeBindingState::RecoveryRequired,
            ) => Self::new(
                format!("{reason}: the worktree-root binding is incomplete"),
                "Review `aethyme broker advanced worktree-root recovery plan`, then run `aethyme broker advanced worktree-root recovery apply --confirm <its digest>`",
            ),
            _ => Self::unreachable(reason),
        }
    }

    /// `archive` is neither present nor proven gone.
    pub(super) fn archive(archive: &Path) -> Self {
        let manifest = std::fs::symlink_metadata(archive.join(MANIFEST_FILE));
        let damaged = match manifest {
            Ok(metadata) => !metadata.is_file(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound && archive.is_dir(),
        };
        if damaged {
            return Self::new(
                format!(
                    "its recovery archive {} has no {MANIFEST_FILE}",
                    archive.display()
                ),
                format!(
                    "Put {MANIFEST_FILE} back, or copy out what you need and move that archive out of its directory"
                ),
            );
        }
        Self::unreachable(format!(
            "its recovery archive {} can be neither read nor proven gone",
            archive.display()
        ))
    }
}

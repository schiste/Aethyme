//! How overlaps, kinds and durability are described.

use super::*;

impl ForbiddenKind {
    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::WorktreeContainer => "worktree container",
            Self::HostCache => "host cache",
            Self::RepositoryCheckout => "repository checkout",
        }
    }

    pub(super) fn remedy(self) -> &'static str {
        match self {
            Self::WorktreeContainer => {
                "move the worktree container (AETHYME_WORKTREE_ROOT or the repository's \
                 [worktrees] root) so it neither contains nor sits inside the host state directory"
            }
            Self::HostCache => {
                "point AETHYME_HOST_CACHE_DIR (or XDG_CACHE_HOME) away from the host state directory"
            }
            Self::RepositoryCheckout => {
                "point AETHYME_HOST_STATE_DIR (or XDG_STATE_HOME) outside the repository"
            }
        }
    }
}

impl Overlap {
    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::Equals => "is",
            Self::Inside => "is inside",
            Self::Contains => "contains",
        }
    }
}

impl DurabilityProfile {
    /// The label a local receipt carries. An unsupported filesystem must not
    /// produce a receipt that reads the same as a supported one (§10.1).
    pub fn receipt_label(&self) -> &'static str {
        if self.supported {
            "local_durable"
        } else {
            "local_unverified"
        }
    }
}

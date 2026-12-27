//! What Git records about worktrees.

use super::*;

mod inventory;
mod listing;
mod lock_checks;
mod locks;

pub use inventory::GitWorktreeInfo;
pub(crate) use inventory::{WorktreeInventoryRunScope, forget_cached_worktree_registration};
pub use locks::BROKER_WORKTREE_LOCK_REASON;

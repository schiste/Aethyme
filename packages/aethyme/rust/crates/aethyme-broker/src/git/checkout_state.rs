//! What is going on inside one checkout.

use super::*;

mod admin_dir;
mod operations;
mod worker_config;

pub(crate) use admin_dir::checked_worktree_git_dir;
pub(super) use admin_dir::worktree_git_dir;
pub use operations::{InProgressOperation, worktree_operation_in_progress};
#[cfg(test)]
pub(super) use worker_config::checkout_worker_default_from_config;
pub(super) use worker_config::git_config_bool_or_unset;

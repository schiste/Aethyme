//! Running the Git commands of a checkout snapshot.

use super::*;

mod call;
mod commit_touches;

pub(crate) use call::{SnapshotGitCall, run_snapshot_git};
pub(super) use commit_touches::commits_touching_paths_from_log;
pub(crate) use commit_touches::untracked_hash_pathspecs;

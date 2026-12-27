//! Reading what Git prints.

use super::*;

mod counts;
mod entry_validation;
mod gitlinks;
mod name_status;
mod paths;
mod records;
mod status_entries;
mod tagged_index;
mod worktree_porcelain;

pub(super) use counts::{parse_commit_count, parse_symmetric_commit_counts};
use entry_validation::valid_index_entry_mode;
pub(super) use entry_validation::{valid_git_object_id, valid_tree_entry_mode_type};
pub(super) use gitlinks::{parse_index_gitlinks, parse_tree_gitlinks};
pub(super) use name_status::{changed_path_log_args, parse_name_status};
pub(super) use paths::{parse_nul_paths, parse_nul_paths_strict, parse_path_lines};
use records::git_listing_invalid;
pub(super) use records::{nul_path_list, nul_terminated_paths, strict_git_listing_records};
pub(super) use status_entries::{
    is_untracked_status, only_unstaged_tracked_deletions, parse_porcelain_entries_z,
    parse_porcelain_entries_z_with_path_limit,
};
pub(super) use tagged_index::{missing_worktree_path_list, tagged_index_paths};
pub(super) use worktree_porcelain::parse_worktree_porcelain_z;

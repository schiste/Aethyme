//! Listing what a checkout holds.

use super::*;

mod ignore_batch;
mod ignored;
mod ignored_command;
mod ignored_entries;
mod ignored_until;
mod index_entries;
mod presence;
mod tracked_changes;

pub(crate) use ignored_command::{
    GitIgnoredPathEntry, GitIgnoredPathKind, ignored_listing_preflight, readonly_listing_command,
};
pub(super) use ignored_command::{ensure_bounded_git_listing_before, ignored_paths_git_command};
use ignored_entries::ignored_directory_is_real;
pub(super) use ignored_entries::{
    is_broker_protected_ignored_path, parse_ignored_paths_with_cap, validate_relative_git_path,
};

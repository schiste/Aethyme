//! The configuration a push query replays.

use super::*;

mod capture;
mod keys;
mod query;

#[cfg(test)]
pub(super) use capture::parse_bounded_git_config;
pub(super) use capture::{
    GitConfigEntry, MAX_PUSH_QUERY_CONFIG_BYTES, MAX_PUSH_QUERY_CONFIG_ENTRIES,
    capture_bounded_git_config,
};
pub(super) use keys::is_repository_context_key;
use keys::{is_remote_config_key, is_rewrite_or_include_key, selected_remote_option};
pub(super) use query::{clear_git_repository_context, push_query_config};

//! Keeping ambient Git configuration and environment away from a command.

use super::*;

mod environment_keys;
mod environment_refusals;
mod graph_verification;
mod hardening;
mod inherited_environment;
mod thread_adoption;

pub(super) use environment_keys::{
    is_git_environment_key, unsafe_graph_git_environment_key,
    unsafe_session_commit_git_environment_key,
};
pub(crate) use environment_refusals::{
    graph_verification_environment_refusal, in_process_git_environment_refused,
    repository_routing_environment_overridden, session_commit_git_environment_refusal,
};
pub(super) use graph_verification::graph_verification_git_enabled;
pub(crate) use graph_verification::graph_verification_git_guard;
pub(super) use hardening::NO_HOOKS_PATH;
#[cfg(test)]
pub(crate) use hardening::with_hardened_git_for_test;
pub(crate) use hardening::{git_is_hardened, harden_git_for_this_process};
pub(crate) use inherited_environment::{
    drop_inherited_git_environment_on_this_thread, remove_git_environment,
};
pub(crate) use thread_adoption::{adopt_git_isolation_on_this_thread, current_git_isolation};

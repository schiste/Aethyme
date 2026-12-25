//! The command-scoped Git deadline and the general Git timeout.

use super::*;

mod bound;
mod budget;
mod generation;
mod scopes;

#[cfg(test)]
pub(crate) use bound::GIT_TIMEOUT_ENV;
#[cfg(test)]
pub(super) use bound::git_timeout_from;
pub(crate) use bound::{default_git_timeout, git_timeout};
pub(crate) use budget::active_git_deadline;
pub(super) use budget::{effective_git_deadline, remaining_git_budget};
pub(crate) use generation::git_timeout_generation;
pub(super) use generation::note_git_timeout;
#[cfg(test)]
pub(crate) use generation::test_remote_queries;
pub(crate) use scopes::{limit_git_until, with_git_deadline, without_git_deadline};

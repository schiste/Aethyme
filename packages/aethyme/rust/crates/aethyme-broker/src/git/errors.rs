//! What a Git operation can fail with.

use super::*;

mod git_error;
mod timeout_context;
mod timeout_detail;
mod timeout_message;
mod timeout_raise;

pub(crate) use git_error::CheckoutDiscoveryFailure;
pub use git_error::GitError;
pub(super) use timeout_context::{
    deadline_is_outer, git_subcommand, git_timeout_directory, outer_deadline_bounds,
};
pub use timeout_detail::{GitTimeoutDetail, GitTimeoutSource};
use timeout_message::display_git_timeout;

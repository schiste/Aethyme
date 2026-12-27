//! Whether a checkout holds uncommitted work.

use super::*;

mod bounded;
mod cleanup_status;
mod dirty_paths;
mod submodules;
mod summary;
mod untracked_readonly;

pub use summary::UncommittedSummary;

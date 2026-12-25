//! Moving a checkout and its branches forward.

use super::*;

mod abort;
mod fast_forward;
mod fetch;
mod file_checks;
mod file_restore_removal;
mod filters;
mod hard_reset_removal;
mod rebase;
mod ref_updates;

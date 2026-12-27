//! Turning a failed sparse checkout into a full one.

use super::*;

mod full_checks;
mod identity_checks;
mod materialize;
mod restore_full;
mod state_checks;

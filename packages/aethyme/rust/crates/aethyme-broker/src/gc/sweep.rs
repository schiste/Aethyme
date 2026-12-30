//! The artifact sweep: when it runs, its budget, and what it reclaims.

use super::*;

mod autonomous;
mod autonomous_test;
mod budget_roots;
mod closed_session_move;
mod deadline_sweep_removal;
mod ignored_removal;
mod spacing;

#[cfg(test)]
pub(super) use closed_session_move::DIRECT_REMOVAL_FOR_TEST;
use closed_session_move::direct_removal_deadline;

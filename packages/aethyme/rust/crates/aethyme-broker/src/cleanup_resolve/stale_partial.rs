//! Retirement staging an earlier state of the same checkout left behind.
//!
//! A staging directory with no manifest is not an archive: nothing restores
//! from it and nothing expires it. Yet a file the checkout has since lost may
//! survive only there, so it is removed only when every byte it holds is proven
//! to be in the checkout as well, at a path the reviewed plan archives.
//! Otherwise it is left exactly as it is, and the new archive is written in
//! the one alternate staging place. There are never more than two per session.

use super::*;

mod cut_short_removal;
mod held_checks;
mod proven_removal;
mod settle_entry;
mod settle_removal;
mod staging_types;

use cut_short_removal::remove_only_a_cut_short_record;
pub(super) use held_checks::prove_partial_held_by_checkout;
pub(super) use held_checks::prove_recorded_tips_held;
pub(super) use proven_removal::remove_proven_partial;
pub(super) use settle_entry::StagingTree;
pub(super) use settle_entry::settle_retirement_staging;
pub(super) use settle_entry::settle_spare_staging;
#[cfg(test)]
pub(super) use settle_entry::spare_deadline;
use settle_removal::check_time;
use settle_removal::proof_git_deadline;
use settle_removal::settle_one;
use staging_types::Staging;
pub(super) use staging_types::Unproven;
use staging_types::operational;
pub(super) use staging_types::retirement_staging_names;

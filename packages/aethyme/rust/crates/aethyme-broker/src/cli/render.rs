//! Formatting and process helpers shared by several command groups.

use super::*;

mod git_reads;
mod output;
mod shortening;
mod units;
mod warnings;

pub(super) use git_reads::git_lines;
pub(super) use git_reads::git_output;
pub(super) use git_reads::short_commit;
pub(super) use output::print_json;
pub(super) use output::to_usage;
pub(super) use shortening::capped_join;
pub(super) use shortening::short;
pub(super) use shortening::short_sha;
pub(super) use shortening::truncate;
pub(super) use units::duration_label;
pub(super) use units::human_bytes;
pub(super) use units::now_ms;
pub(super) use units::plural;
pub(super) use warnings::print_checks;
pub(super) use warnings::print_overlap_warnings;
pub(super) use warnings::print_promoted_conflict_warnings;
pub(super) use warnings::render_capped;

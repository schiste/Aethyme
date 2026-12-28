//! Finding build artifacts and recovery archives, and saying why some are left.

use super::*;

mod admission;
mod archive_verdict;
mod bounded_walk;
mod clock;
mod declined_verdict;
mod exclusions;
mod full_scan;
mod ignored_roots;
mod live_overlap;
mod types;
mod walk_entries;
mod witness;

pub(super) use admission::AdmissionDue;
pub(crate) use archive_verdict::orphan_root_archive_refusal;
pub(super) use archive_verdict::recovery_archive_disposition;
pub(super) use bounded_walk::collect_artifact_dirs_bounded_with_opaque_ignored_roots;
pub(crate) use clock::{cutoff, utc_day_floor_ms};
pub(super) use clock::{now_ms, sum_inode_estimates};
pub(super) use declined_verdict::{declined_artifacts, recovery_archive_minimum_age_elapsed};
pub(super) use exclusions::{ArtifactExclusions, days_between, is_real_directory};
pub(super) use full_scan::collect_artifact_scan_until;
pub(super) use ignored_roots::{
    collect_artifact_dirs_bounded, discover_ignored_directory_roots_bounded,
};
pub(super) use live_overlap::{
    canonical_worktrees, overlaps_canonical_worktrees, overlaps_live_worktree,
};
use types::IgnoredDirectoryDiscovery;
pub(super) use types::{ArtifactCandidates, ArtifactScan, BoundedArtifactDiscovery};
#[cfg(test)]
pub(super) use walk_entries::collect_artifact_dirs;
pub(super) use walk_entries::{collect_artifact_dirs_with_extras, collect_artifact_scan};
#[cfg(test)]
pub(super) use witness::artifact_witness_for;
pub(super) use witness::{artifact_witness_for_with_extras, is_known_artifact_name};

//! How much one sweep may scan.

use super::*;

/// How deep below a worktree root a build directory is looked for. Deep enough
/// for nested workspaces and package directories, shallow enough to keep the
/// scan bounded on large trees.
pub(in super::super) const ARTIFACT_SCAN_DEPTH: usize = 6;

/// Maximum number of directory entries the artifact scanner examines in one
/// worktree pass. The wall-clock budget remains the primary limit; this also
/// bounds broad trees when metadata calls are unusually cheap.
pub(in super::super) const ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET: usize = 16_384;

/// Test-only: lower `ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET` for every
/// autonomous sweep pass a throwaway repository runs.
///
/// A suite that needs a pass to stop part-way cannot get one from a short
/// wall-clock budget: a fast runner finishes the whole fixture inside it, and
/// the test then fails on every retry of that shard. An entry count stops the
/// pass at the same point on every machine. `0` stops discovery before it
/// examines anything, so the pass is incomplete without removing a cache.
///
/// It can only lower the cap, never raise it, and it is honoured only for a
/// repository under the system temporary directory, the same narrowing as
/// `AETHYME_TEST_AVAILABLE_BYTES`.
pub const TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV: &str =
    "AETHYME_TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES";

pub(in super::super) fn artifact_sweep_discovery_entry_budget(repository: &Path) -> usize {
    artifact_sweep_discovery_entry_budget_from(
        std::env::var_os(TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV).as_deref(),
        repository,
    )
}

/// [`artifact_sweep_discovery_entry_budget`] with the environment value
/// supplied, so the narrowing is tested without mutating the process
/// environment.
pub(in super::super) fn artifact_sweep_discovery_entry_budget_from(
    value: Option<&std::ffi::OsStr>,
    repository: &Path,
) -> usize {
    value
        .and_then(|value| value.to_str())
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|_| crate::host_state::path_is_ephemeral(repository))
        .map_or(ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET, |entries| {
            entries.min(ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET)
        })
}

/// How long a recorded-size plan spends looking for build directories in
/// retained worktrees before it stops and reports how many it did not scan.
/// `doctor`, `certify` and the verify loop take that path, and on a
/// repository with hundreds of retained worktrees an unbounded walk ran for
/// minutes (#460). The explicit `gc plan --full-scan` path has no such scan
/// budget.
pub const HEALTH_CHECK_ARTIFACT_SCAN_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(10);

/// Default cap for an operator's manual `gc plan` inventory. `--full-scan`
/// retains the exhaustive reviewed plan path for repositories that need it.
pub(crate) const MANUAL_GC_PLAN_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// An ignored directory must be larger than this before `gc plan` reports it
/// as an unclassified artifact. Small ignored directories are common project
/// metadata and would make the evidence list noisy without helping an
/// operator find meaningful disk pressure.
pub const UNCLASSIFIED_ARTIFACT_REPORT_THRESHOLD_BYTES: u64 = 4 * 1024;

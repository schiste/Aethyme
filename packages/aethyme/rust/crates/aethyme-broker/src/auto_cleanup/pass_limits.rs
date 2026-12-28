//! Keys and limits of one auto-cleanup pass and its cohort scan.

use super::*;

/// Meta key holding the last auto-cleanup report, which `status` and
/// `gc plan` show.
pub(crate) const AUTO_CLEANUP_LAST_REPORT_KEY: &str = "auto_cleanup.last_report";

pub(super) const AUTO_CLEANUP_CURSOR_KEY: &str = "auto_cleanup.cursor";

pub(super) const AUTO_CLEANUP_CURSOR_VERSION: u32 = 3;

pub(super) const CLEANUP_COHORT_SCAN_PAGE_SIZE: usize = 16;

/// Sessions per second a paced cohort-index lap resolves at most in the
/// detached worker. Each one canonicalizes a checkout path and looks up its
/// Git directory; a full lap over several thousand sessions then spreads
/// over tens of seconds instead of one burst of filesystem and SQLite work.
pub(super) const CLEANUP_COHORT_SCAN_ROWS_PER_SECOND: u32 = 256;

/// Where a paced cohort-index refresh stopped.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CleanupCohortScanProgress {
    /// The index state after the last page, `None` when it has none.
    pub(crate) state: Option<crate::store::cleanup_cohort::CleanupCohortScanState>,
    /// The unattended pacer stopped the lap for critical memory pressure.
    pub(crate) pressure_stopped: bool,
}

/// Paging under capacity pressure never selects more checkouts for removal
/// in one pass than a single page could before (32 groups), so removal is
/// no faster per pass than it was; it only stops spending passes on pages
/// of checkouts it keeps.
pub(super) const AUTO_CLEANUP_MAX_SELECTED_PER_PASS: usize = 32;

pub(super) const CLEANUP_COHORT_UNBOUNDED_PAGE_CAP: usize = 128;

/// The background compact lane admits an archive attempt only when it can
/// reserve this much time after the alias snapshot and ownership proof.
pub(crate) const AUTO_COMPACTION_MIN_BUDGET: Duration = Duration::from_secs(60);

/// Closed checkouts whose leaked artifact-use markers one apply pass may
/// reconcile; the rest wait for the next pass.
pub(super) const AUTO_RECONCILE_MAX_CHECKOUTS_PER_PASS: usize = 16;

/// Bound discovery of ignored roots before whole-checkout cleanup considers
/// their existing policy classifications.
pub(super) const IGNORED_PATH_LISTING_BUDGET: Duration = Duration::from_secs(15);

//! Why landing was not proven, and the counts of a run.

use super::*;

/// Why commits are not proven landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Git answered: a commit is not in the default branch, or the archive
    /// holds work outside any commit.
    NotLanded(String),
    /// No answer either way (a budget, a deadline, a Git failure, a tip
    /// that moved): kept, and reported as unproven, not as unlanded.
    Unproven(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLanded(why) | Self::Unproven(why) => formatter.write_str(why),
        }
    }
}

/// Counts of each decision, for telemetry and the pass report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LandingStats {
    pub tip_reads: u64,
    pub tip_memo_hits: u64,
    pub live_tip_checks: u64,
    pub live_tip_moved: u64,
    pub duplicate_commits: u64,
    pub cached_contained: u64,
    pub cached_not_contained: u64,
    pub probes: u64,
    pub probe_contained: u64,
    pub probe_not_contained: u64,
    pub probe_unproven: u64,
    pub probe_timeouts: u64,
    pub budget_spent: u64,
    pub tip_advanced: u64,
    pub tip_reset: u64,
}

impl LandingStats {
    /// The counts by stable name, for the pass report.
    pub fn as_map(&self) -> BTreeMap<String, u64> {
        [
            ("tip_reads", self.tip_reads),
            ("tip_memo_hits", self.tip_memo_hits),
            ("live_tip_checks", self.live_tip_checks),
            ("live_tip_moved", self.live_tip_moved),
            ("duplicate_commits", self.duplicate_commits),
            ("cached_contained", self.cached_contained),
            ("cached_not_contained", self.cached_not_contained),
            ("probes", self.probes),
            ("probe_contained", self.probe_contained),
            ("probe_not_contained", self.probe_not_contained),
            ("probe_unproven", self.probe_unproven),
            ("probe_timeouts", self.probe_timeouts),
            ("budget_spent", self.budget_spent),
            ("tip_advanced", self.tip_advanced),
            ("tip_reset", self.tip_reset),
        ]
        .into_iter()
        .map(|(name, count)| (name.to_string(), count))
        .collect()
    }
}

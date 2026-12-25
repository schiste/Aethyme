//! The prover, its cached facts and its budgets.

use super::*;

#[derive(Debug, Clone, Default)]
pub(super) struct RepositoryFacts {
    /// The default tip every fact below is relative to.
    pub(super) tip: String,
    /// Proven by this process; never persisted.
    pub(super) contained: BTreeSet<String>,
    pub(super) not_contained: BTreeSet<String>,
    /// Commits this process asked about: only these are saved.
    pub(super) asked: BTreeSet<String>,
    pub(super) resolved_at: Option<Instant>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct CacheFile {
    pub(super) schema: u32,
    pub(super) repositories: Vec<CachedRepository>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CachedRepository {
    pub(super) repository: PathBuf,
    pub(super) tip: String,
    pub(super) not_contained: BTreeSet<String>,
}

/// What one Git read gave.
pub(super) enum Read {
    Success(String),
    /// Exit status 1: a definite "no" from `merge-base --is-ancestor`.
    No,
    Failed,
    TimedOut,
    /// The process budget was spent before the read started.
    BudgetSpent,
}

/// Proves commits landed, remembering what it learned (see the module).
#[derive(Debug)]
pub struct LandingProver {
    pub(super) repositories: BTreeMap<PathBuf, RepositoryFacts>,
    pub(super) probe_budget: Duration,
    pub(super) process_budget: Duration,
    pub(super) reading: Duration,
    pub(super) stats: LandingStats,
}

impl Default for LandingProver {
    fn default() -> Self {
        Self::with_budgets(PROBE_BUDGET, PROCESS_PROBE_BUDGET)
    }
}

impl LandingProver {
    /// A prover with an explicit budget per probe and for all of the
    /// process's reads (tip and range reads keep [`PROBE_BUDGET`] each).
    pub fn with_budgets(probe_budget: Duration, process_budget: Duration) -> Self {
        Self {
            repositories: BTreeMap::new(),
            probe_budget,
            process_budget,
            reading: Duration::ZERO,
            stats: LandingStats::default(),
        }
    }

    pub fn stats(&self) -> &LandingStats {
        &self.stats
    }

    /// Forget when each tip was read, so the next question reads it again.
    pub fn expire_tips(&mut self) {
        for facts in self.repositories.values_mut() {
            facts.resolved_at = None;
        }
    }
}

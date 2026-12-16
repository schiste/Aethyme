//! `[proof.budget]` and `[proof.kill]`: the hard limits and the kill
//! criteria of the proof lane, with their defaults.

use serde::{Deserialize, Serialize};

/// `[proof.budget]`: hard limits; refused work is recorded, never queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProofBudget {
    pub max_targets_per_pr: u32,
    /// Per UTC day, across every session of the repository.
    pub max_runs_per_day: u32,
    pub max_tokens_per_target: u64,
    pub max_tokens_per_day: u64,
    pub max_wall_seconds_per_target: u64,
}

impl Default for ProofBudget {
    fn default() -> Self {
        Self {
            max_targets_per_pr: 2,
            max_runs_per_day: 10,
            // Measured 2026-12-16: the first real breeze run (python-semver
            // `Version.is_compatible`, proved, 6 compiles) charged 408k
            // tokens, mostly cache-creation input. 400k would have killed it.
            max_tokens_per_target: 800_000,
            max_tokens_per_day: 6_000_000,
            max_wall_seconds_per_target: 1_800,
        }
    }
}

/// `[proof.kill]`: when `proof stats` says the lane should be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProofKillCriteria {
    pub window_days: u32,
    /// Runs (proved, refuted or unknown) needed before any verdict.
    pub min_targets: u32,
    /// Fewer replayed refutations in the window means "disable".
    pub min_confirmed_bugs: u32,
    pub max_tokens_per_confirmed_bug: u64,
}

impl Default for ProofKillCriteria {
    fn default() -> Self {
        Self {
            window_days: 14,
            min_targets: 10,
            min_confirmed_bugs: 1,
            max_tokens_per_confirmed_bug: 8_000_000,
        }
    }
}

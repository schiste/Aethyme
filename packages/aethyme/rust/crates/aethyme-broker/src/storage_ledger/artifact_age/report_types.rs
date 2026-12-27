//! What the max-age step reports.

use super::*;

/// What the step did to one class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassOutcome {
    /// Artifacts found (Cargo targets, or candidate roots).
    pub found: u64,
    /// Removed whole because unused for the max age, and their bytes.
    pub removed_for_age: u64,
    pub removed_for_age_bytes: u64,
    /// Superseded local build units pruned out of targets in use (no
    /// pile-up), and their logical bytes.
    pub pruned_for_pile_up: u64,
    pub pruned_for_pile_up_bytes: u64,
    /// Kept because a build holds them or they were used within the max
    /// age (targets), or recently changed (roots).
    pub kept_in_use: u64,
    /// Kept because nothing proves them removable (tracked or not ignored,
    /// no tag, a foreign file, a repository that exists).
    pub kept_unproven: u64,
    /// The age of the least recently used artifact still present after the
    /// pass, among those with a known age: within the max age unless one is
    /// kept as unproven or in use by a running build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_kept_age_ms: Option<u64>,
}

impl ClassOutcome {
    pub(super) fn kept_aged(&mut self, age_ms: u64) {
        self.oldest_kept_age_ms = Some(self.oldest_kept_age_ms.unwrap_or(0).max(age_ms));
    }
}

/// What the step did this pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAgeReport {
    pub max_age_hours: u64,
    /// By class name ([`SESSION_SCRATCH_BUILD`], [`MAIN_CHECKOUT_TARGET`],
    /// [`LEFTOVER_WORKTREE_ROOT`]).
    pub classes: BTreeMap<String, ClassOutcome>,
    /// `done`, `deadline` or `lock_lost`.
    pub stop: String,
}

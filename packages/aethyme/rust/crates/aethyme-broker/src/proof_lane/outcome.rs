//! What one proof attempt ended as, and the tokens it spent.

use serde::{Deserialize, Serialize};

/// What one target's attempt ended as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofOutcome {
    Proved,
    Refuted,
    Unknown,
    Error,
    SkippedBudget,
}

impl ProofOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Refuted => "refuted",
            Self::Unknown => "unknown",
            Self::Error => "error",
            Self::SkippedBudget => "skipped_budget",
        }
    }

    /// An adapter actually ran (everything but a budget refusal).
    pub fn is_run(self) -> bool {
        self != Self::SkippedBudget
    }

    /// Proved or refuted: the symbol at this digest needs no new attempt.
    pub fn is_decisive(self) -> bool {
        matches!(self, Self::Proved | Self::Refuted)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
}

impl TokenUsage {
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

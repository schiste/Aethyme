//! Stable names of the composition enums.

use super::*;

impl Producer {
    pub fn profile(&self) -> &str {
        match self {
            Self::LegacyGitReplay => LEGACY_GIT_REPLAY_PROFILE,
            Self::Composer { profile } | Self::Resolver { profile } => profile,
        }
    }
}

impl CompositionMode {
    pub fn code(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Structural => "structural",
            Self::Hybrid => "hybrid",
            Self::Preserved => "preserved",
            Self::Synthesized => "synthesized",
        }
    }
}

impl ConflictReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::DeleteModify => "delete_modify",
            Self::AddAdd => "add_add",
            Self::Mode => "mode",
            Self::Binary => "binary",
            Self::MovedBlock => "moved_block",
            Self::AmbiguousAnchor => "ambiguous_anchor",
            Self::DirectoryFile => "directory_file",
        }
    }
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownBase => "unknown_base",
            Self::DependencyCycle => "dependency_cycle",
            Self::MissingInput => "missing_input",
            Self::CompetingRevisions => "competing_revisions",
            Self::FileNamespaceConflict => "file_namespace_conflict",
            Self::BudgetExhausted => "budget_exhausted",
            Self::InseparableSelection => "inseparable_selection",
            Self::UnsafePlan => "unsafe_plan",
            Self::UntrustedPolicy => "untrusted_policy",
            Self::CheckoutDrift => "checkout_drift",
            Self::OwnershipViolation => "ownership_violation",
        }
    }
}

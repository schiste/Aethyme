//! Closed vocabularies carried by some edge attributes.

use serde::{Deserialize, Serialize};

/// Status of a decision-record edge (`Decides`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    Active,
    Superseded,
    Rejected,
}

impl DecisionStatus {
    pub const fn name(self) -> &'static str {
        match self {
            DecisionStatus::Active => "active",
            DecisionStatus::Superseded => "superseded",
            DecisionStatus::Rejected => "rejected",
        }
    }
}

pub const ALL_DECISION_STATUSES: &[DecisionStatus] = &[
    DecisionStatus::Active,
    DecisionStatus::Superseded,
    DecisionStatus::Rejected,
];

/// Sub-kind of a `References` edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKindHint {
    SeeAlso,
    Mentions,
    Alternative,
}

impl ReferenceKindHint {
    pub const fn name(self) -> &'static str {
        match self {
            ReferenceKindHint::SeeAlso => "see_also",
            ReferenceKindHint::Mentions => "mentions",
            ReferenceKindHint::Alternative => "alternative",
        }
    }
}

pub const ALL_REFERENCE_KIND_HINTS: &[ReferenceKindHint] = &[
    ReferenceKindHint::SeeAlso,
    ReferenceKindHint::Mentions,
    ReferenceKindHint::Alternative,
];

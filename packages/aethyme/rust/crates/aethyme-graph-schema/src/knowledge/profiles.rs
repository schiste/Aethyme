//! Authored product records, independent of their translations and implementation.
use super::Visibility;
use serde::{Deserialize, Serialize};

mod validation;
pub use validation::Coverage;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    /// The stable graph node identity. All editions share it.
    pub id: String,
    pub revision: String,
    pub lifecycle: Lifecycle,
    pub provenance: Provenance,
    pub editions: Vec<Edition>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edition {
    pub language: String,
    pub edition: String,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub source: String,
    pub source_revision: String,
    pub actor: Actor,
    pub rationale: String,
    #[serde(default)]
    pub rejected_alternatives: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub evidence_id: String,
    pub resource_revision: String,
    pub implementation_revision: String,
    pub passed: bool,
    pub visibility: Visibility,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    pub editorial: Editorial,
    pub applicability: Applicability,
    pub implementation: Implementation,
    pub authority: Authority,
    pub visibility: Visibility,
}

macro_rules! dimension {
    ($name:ident { $($item:ident),+ }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name { $($item),+ }
    };
}

dimension!(Editorial {
    Draft,
    InReview,
    Approved,
    Withdrawn
});
dimension!(Applicability {
    Planned,
    Current,
    Historical
});
dimension!(Implementation {
    Unknown,
    NotApplicable,
    Unimplemented,
    Partial,
    Shipped
});
dimension!(Authority {
    Advisory,
    Normative
});
dimension!(Actor {
    Human,
    Agent,
    Automation
});
dimension!(Verification {
    Unknown,
    Stale,
    Failed,
    Verified
});

/// An optional facet, never an implied dependency on another profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "profile",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Profile {
    Vision(String),
    Principle(String),
    Strategy(String),
    Goal(String),
    Metric(String),
    Persona(String),
    UserProblem(String),
    Research(String),
    Feature(String),
    AcceptanceScenario(String),
    Contract(String),
    Decision(String),
    Proposal(String),
    Milestone(String),
    Task(String),
    Lesson(String),
    Incident(String),
    Evaluation(String),
}

impl Resource {
    pub fn authoritative(&self) -> bool {
        self.lifecycle.authority == Authority::Normative
            && self.lifecycle.editorial == Editorial::Approved
            && self.lifecycle.applicability != Applicability::Historical
    }

    /// The caller resolves inherited restrictions before providing the clearance.
    pub fn visible(&self, domain: Visibility, clearance: Visibility) -> bool {
        domain.max(self.lifecycle.visibility) <= clearance
    }

    /// A failed current check dominates a pass. Older checks never establish a pass.
    pub fn verification(&self, implementation_revision: &str) -> Verification {
        let mut state = Verification::Unknown;
        for receipt in &self.evidence {
            if receipt.resource_revision != self.revision
                || receipt.implementation_revision != implementation_revision
            {
                if state == Verification::Unknown {
                    state = Verification::Stale
                }
            } else if !receipt.passed {
                return Verification::Failed;
            } else if matches!(
                self.lifecycle.implementation,
                Implementation::Partial | Implementation::Shipped
            ) {
                state = Verification::Verified;
            }
        }
        state
    }
}

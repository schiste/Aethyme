//! What a resolution and an attempt can be.

use super::*;

/// An accepted proposal, materialized as a new candidate.
#[derive(Debug, Clone)]
pub struct SynthesizedCandidate {
    /// Produced by [`Producer::Resolver`]; unverified like every candidate.
    pub candidate: Candidate,
    pub group_record: RecordRef,
}

#[derive(Debug, Clone)]
pub enum ResolutionOutcome {
    Synthesized(Box<SynthesizedCandidate>),
    Failed {
        state: ResolutionFailure,
        detail: String,
    },
}

impl ResolutionOutcome {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Synthesized(_) => "synthesized",
            Self::Failed { state, .. } => state.code(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Resolution {
    pub outcome: ResolutionOutcome,
    /// The attempt charged, or `None` when the allowance was already spent.
    pub attempt: Option<u32>,
    /// The decision's allowance after this attempt.
    pub allowance: Allowance,
}

/// Durable state of one asynchronous, session-bound synthesis attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionAttemptState {
    /// The attempt has been charged and its exact request exported. A caller
    /// must use a separate pre-dispatch transition before external dispatch.
    Exported,
    /// The attempt is marked for external dispatch. A caller must not dispatch
    /// it again; a missing response remains unknown until imported.
    Dispatching,
    /// The caller recorded that delivery or completion is uncertain. A late
    /// response for this same token may still be imported exactly once.
    OutcomeUnknown,
    /// One response digest is fixed and is being validated/materialized.
    Importing,
    /// The response was settled as a failure or an unverified candidate.
    Settled,
}

impl ResolutionAttemptState {
    pub fn code(self) -> &'static str {
        match self {
            Self::Exported => "exported",
            Self::Dispatching => "dispatching",
            Self::OutcomeUnknown => "outcome_unknown",
            Self::Importing => "importing",
            Self::Settled => "settled",
        }
    }

    pub(super) fn parse(text: &str) -> Result<Self, ResolutionError> {
        match text {
            "exported" => Ok(Self::Exported),
            "dispatching" => Ok(Self::Dispatching),
            "outcome_unknown" => Ok(Self::OutcomeUnknown),
            "importing" => Ok(Self::Importing),
            "settled" => Ok(Self::Settled),
            _ => Err(invalid(format!(
                "unknown asynchronous attempt state {text}"
            ))),
        }
    }
}

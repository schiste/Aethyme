//! How far an envelope can be trusted, and whether two can be compared.

use super::*;

impl AnalysisEnvelope {
    /// The most severe reading across the four dimensions.
    pub fn status(&self) -> Status {
        match self.outcome {
            Outcome::Incompatible => return Status::Incompatible,
            Outcome::Unavailable | Outcome::Unknown => return Status::Unavailable,
            Outcome::Available => {}
        }
        if self.freshness == Freshness::Stale {
            return Status::Stale;
        }
        if self.limits == Limits::Truncated {
            return Status::Truncated;
        }
        if self.freshness == Freshness::Exact
            && self.coverage == Coverage::CompleteWithinProfile
            && self.limits == Limits::WithinLimits
        {
            Status::Complete
        } else {
            Status::Partial
        }
    }

    /// True only when an empty result means "none exist within this profile":
    /// available, exact, complete within the profile and not truncated.
    pub fn absence_is_evidence(&self) -> bool {
        self.status() == Status::Complete
    }
}

/// Whether results under two profiles can be compared or combined.
pub fn compare_profiles(base: &ProfileRef, candidate: &ProfileRef) -> Result<(), AnalysisError> {
    if base == candidate {
        Ok(())
    } else {
        Err(AnalysisError::IncompatibleProfile {
            base: profile_label(base),
            candidate: profile_label(candidate),
        })
    }
}

fn profile_label(profile: &ProfileRef) -> String {
    match profile {
        ProfileRef::Pinned(id) => id.to_string(),
        ProfileRef::Legacy(name) => format!("legacy:{name}"),
    }
}

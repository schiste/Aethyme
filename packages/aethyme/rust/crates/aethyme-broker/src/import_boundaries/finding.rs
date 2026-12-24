//! What a finding requires.

use super::*;

impl ImportBoundaryFinding {
    /// Error mode refuses a newly added forbidden import it saw, and a change
    /// it could not check because of the change itself, unless an exemption
    /// applies. `unavailable` (the cache could not answer) never refuses.
    pub fn refuses_in_error_mode(&self) -> bool {
        self.level == BoundaryLevel::Error && self.needs_exemption()
    }

    /// Whether the finding is worth showing at all.
    pub fn is_reportable(&self) -> bool {
        self.level != BoundaryLevel::Off
            && (self.status != ImportCheckStatus::Clean || !self.warnings.is_empty())
    }

    /// Whether the change adds a forbidden import, or cannot be checked
    /// because of itself, and nothing exempts it.
    pub fn needs_exemption(&self) -> bool {
        matches!(
            self.status,
            ImportCheckStatus::Violations | ImportCheckStatus::Unknown
        ) && self.exemptions.is_empty()
    }

    /// Record the exemptions that apply to a violation or an unknown.
    pub fn with_exemptions(mut self, policy: &BoundaryPolicy, evidence: &BoundaryEvidence) -> Self {
        if matches!(
            self.status,
            ImportCheckStatus::Violations | ImportCheckStatus::Unknown
        ) {
            self.exemptions = policy.exemptions(evidence);
        }
        self
    }
}

//! Which crossings are exempt.

use super::*;

impl BoundaryPolicy {
    /// Why enforcement does not apply to a finding, given what the caller
    /// knows: each exempting label, then the commit trailer's reason.
    pub fn exemptions(&self, evidence: &BoundaryEvidence) -> Vec<BoundaryExemption> {
        let mut exemptions = Vec::new();
        for label in &evidence.labels {
            if self.label_exempts(label) {
                exemptions.push(BoundaryExemption {
                    source: "label".into(),
                    detail: label.trim().to_string(),
                });
            }
        }
        if let Some(reason) = &evidence.trailer_reason {
            exemptions.push(BoundaryExemption {
                source: "trailer".into(),
                detail: reason.clone(),
            });
        }
        exemptions
    }

    /// Whether a pull request label exempts a change.
    pub fn label_exempts(&self, label: &str) -> bool {
        self.exempt_labels
            .iter()
            .any(|exempt| exempt.eq_ignore_ascii_case(label.trim()))
    }
}

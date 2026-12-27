//! Digest and redaction of a report.

use super::*;

impl QualityReport {
    pub fn with_computed_digest(mut self) -> Self {
        self.provenance.report_digest.clear();
        self.provenance.report_digest = self.computed_digest();
        self
    }

    pub fn computed_digest(&self) -> String {
        let mut unsigned = self.clone();
        unsigned.provenance.report_digest.clear();
        let bytes = serde_json::to_vec(&unsigned).expect("quality report is serializable");
        sha256(&bytes)
    }

    pub(super) fn redacted(&self) -> Self {
        let mut redacted = self.clone();
        for gate in &mut redacted.gates {
            gate.rerun = gate.rerun.as_deref().map(redact_publication_text);
            gate.artifact = gate.artifact.as_deref().map(redact_publication_text);
        }
        redacted
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

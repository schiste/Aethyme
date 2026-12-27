//! Reading and validating a report.

use super::*;

impl QualityReport {
    pub fn from_path(path: &Path) -> Result<Self, QualityReportError> {
        let bytes = std::fs::read(path).map_err(|source| QualityReportError::Read {
            path: path.display().to_string(),
            source,
        })?;
        if bytes.len() > QUALITY_REPORT_MAX_INPUT_BYTES {
            return Err(QualityReportError::Invalid(format!(
                "report exceeds the {}-byte input bound",
                QUALITY_REPORT_MAX_INPUT_BYTES
            )));
        }
        let report: Self = serde_json::from_slice(&bytes)?;
        report.validate()?;
        Ok(report)
    }

    pub fn validate(&self) -> Result<(), QualityReportError> {
        if self.schema_version != QUALITY_REPORT_SCHEMA_VERSION {
            return Err(QualityReportError::Invalid(format!(
                "schema_version {} is unsupported; expected {}",
                self.schema_version, QUALITY_REPORT_SCHEMA_VERSION
            )));
        }
        validate_repository(&self.repository)?;
        if self.pull_request <= 0 {
            return Err(QualityReportError::Invalid(
                "pull_request must be positive".into(),
            ));
        }
        validate_sha("revision", &self.revision)?;
        validate_sha("base_revision", &self.base_revision)?;
        if self.gates.len() > QUALITY_REPORT_MAX_GATES {
            return Err(QualityReportError::Invalid(format!(
                "gates exceeds the {}-entry bound",
                QUALITY_REPORT_MAX_GATES
            )));
        }
        if self.scope.digest.len() != 64 || !is_hex(&self.scope.digest) {
            return Err(QualityReportError::Invalid(
                "scope.digest must be a 64-character SHA-256 digest".into(),
            ));
        }
        if self.totals.gates != self.gates.len() as u64 {
            return Err(QualityReportError::Invalid(format!(
                "totals.gates ({}) does not match gates length ({})",
                self.totals.gates,
                self.gates.len()
            )));
        }
        let passed = self
            .gates
            .iter()
            .filter(|gate| {
                matches!(
                    gate.status,
                    QualityGateStatus::Passed | QualityGateStatus::Cached
                )
            })
            .count() as u64;
        let failed = self
            .gates
            .iter()
            .filter(|gate| {
                matches!(
                    gate.status,
                    QualityGateStatus::Failed | QualityGateStatus::Error
                )
            })
            .count() as u64;
        let skipped = self
            .gates
            .iter()
            .filter(|gate| matches!(gate.status, QualityGateStatus::Skipped))
            .count() as u64;
        let cached = self
            .gates
            .iter()
            .filter(|gate| matches!(gate.cache, QualityGateCache::Hit))
            .count() as u64;
        if self.totals.passed != passed
            || self.totals.failed != failed
            || self.totals.skipped != skipped
            || self.totals.cached != cached
        {
            return Err(QualityReportError::Invalid(
                "quality report totals do not match per-gate evidence".into(),
            ));
        }
        for (index, gate) in self.gates.iter().enumerate() {
            validate_token(&format!("gates[{index}].id"), &gate.id, 128)?;
            if let Some(rerun) = &gate.rerun {
                validate_publication_text(&format!("gates[{index}].rerun"), rerun, 512)?;
            }
            if let Some(artifact) = &gate.artifact {
                validate_publication_text(&format!("gates[{index}].artifact"), artifact, 1024)?;
            }
        }
        validate_token(
            "provenance.runner_version",
            &self.provenance.runner_version,
            128,
        )?;
        validate_token(
            "provenance.policy_version",
            &self.provenance.policy_version,
            128,
        )?;
        if self.provenance.report_digest.len() != 64 || !is_hex(&self.provenance.report_digest) {
            return Err(QualityReportError::Invalid(
                "provenance.report_digest must be a 64-character SHA-256 digest".into(),
            ));
        }
        let expected = self.computed_digest();
        if expected != self.provenance.report_digest {
            return Err(QualityReportError::Invalid(
                "provenance.report_digest does not match the canonical report".into(),
            ));
        }
        Ok(())
    }
}

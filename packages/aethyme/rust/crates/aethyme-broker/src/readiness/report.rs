//! Assembling a report from its dimensions.

use super::*;

impl ReadinessReport {
    pub fn from_dimensions(
        repository_mode: RepositoryReadinessMode,
        source_head: Option<String>,
        deployment_digest: Option<String>,
        mut dimensions: Vec<ReadinessDimension>,
    ) -> Self {
        dimensions.sort_by_key(|dimension| dimension.id);
        let blockers = dimensions
            .iter()
            .filter(|dimension| dimension.state == ReadinessState::NotReady)
            .map(ReadinessFinding::from)
            .collect::<Vec<_>>();
        let warnings = dimensions
            .iter()
            .filter(|dimension| {
                matches!(
                    dimension.state,
                    ReadinessState::Limited | ReadinessState::Unknown
                )
            })
            .map(ReadinessFinding::from)
            .collect::<Vec<_>>();
        let operating_mode = classify_operating_mode(repository_mode, &dimensions);
        Self {
            schema_version: READINESS_SCHEMA_VERSION,
            repository_mode,
            operating_mode,
            source_head,
            deployment_digest,
            dimensions,
            blockers,
            warnings,
            maintainer_history_state: "missing".into(),
            maintainer_history_reason: Some("broker history was not inspected".into()),
            maintainer_advisories: Vec::new(),
        }
    }

    pub fn meets(&self, required: RepositoryOperatingMode) -> bool {
        operating_mode_rank(self.operating_mode) >= operating_mode_rank(required)
    }
}

impl From<&ReadinessDimension> for ReadinessFinding {
    fn from(dimension: &ReadinessDimension) -> Self {
        Self {
            dimension: dimension.id,
            state: dimension.state,
            summary: dimension.summary.clone(),
            remediation: dimension.remediation.clone(),
        }
    }
}

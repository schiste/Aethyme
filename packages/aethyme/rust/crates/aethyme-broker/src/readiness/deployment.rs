//! The deployment dimension.

use super::*;

pub(super) fn deployment_dimension(
    facts: &CertificationFacts,
    repository_mode: RepositoryReadinessMode,
    canonical_marker: bool,
    local_marker: bool,
    contract: &Option<RepositoryContract>,
) -> ReadinessDimension {
    if canonical_marker && local_marker {
        return dimension_with(
            ReadinessDimensionId::RepositoryDeployment,
            ReadinessState::NotReady,
            "canonical and local-only deployment markers are both present",
            vec![evidence(
                "deployment-markers",
                "the deployment mode is ambiguous",
            )],
            vec![action(
                "Review the deployment and retain exactly one mode",
                Some("aethyme upgrade plan --repo . --diff"),
            )],
        );
    }
    if repository_mode == RepositoryReadinessMode::Absent {
        return dimension_with(
            ReadinessDimensionId::RepositoryDeployment,
            ReadinessState::NotReady,
            "Aethyme is not deployed in this repository",
            Vec::new(),
            vec![action(
                "Deploy the generated agent protocol",
                Some("aethyme deploy --repo ."),
            )],
        );
    }
    let config = check(facts, "certify.config");
    match (contract, config.map(|check| check.status)) {
        (Some(_), Some(CheckStatus::Pass)) => dimension_with(
            ReadinessDimensionId::RepositoryDeployment,
            ReadinessState::Ready,
            "the repository deployment marker and configuration are valid",
            vec![evidence(
                "deployment-mode",
                match repository_mode {
                    RepositoryReadinessMode::Canonical => "canonical deployment",
                    RepositoryReadinessMode::LocalOnly => "local-only deployment",
                    RepositoryReadinessMode::Absent => unreachable!(),
                },
            )],
            Vec::new(),
        ),
        _ => dimension_with(
            ReadinessDimensionId::RepositoryDeployment,
            ReadinessState::NotReady,
            "the repository deployment is incomplete or invalid",
            config
                .map(|check| evidence(check.id, check.detail.clone()))
                .into_iter()
                .collect(),
            vec![action(
                "Inspect the exact migration required",
                Some("aethyme upgrade plan --repo . --diff"),
            )],
        ),
    }
}

pub(super) fn undeployed_report(reason: String) -> ReadinessReport {
    let dimensions = ReadinessDimensionId::ORDERED
        .into_iter()
        .map(|id| {
            if id == ReadinessDimensionId::RepositoryDeployment {
                dimension_with(
                    id,
                    ReadinessState::NotReady,
                    reason.clone(),
                    Vec::new(),
                    Vec::new(),
                )
            } else if matches!(
                id,
                ReadinessDimensionId::GraphAvailability
                    | ReadinessDimensionId::UpgradeCompatibility
            ) {
                dimension_with(
                    id,
                    ReadinessState::NotApplicable,
                    "not applicable until the repository is deployed",
                    Vec::new(),
                    Vec::new(),
                )
            } else {
                dimension_with(
                    id,
                    ReadinessState::Unknown,
                    "cannot inspect this dimension without a deployed Git repository",
                    Vec::new(),
                    Vec::new(),
                )
            }
        })
        .collect();
    ReadinessReport::from_dimensions(RepositoryReadinessMode::Absent, None, None, dimensions)
}

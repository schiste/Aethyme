//! Inspecting a repository.

use super::*;

/// Inspect repository and coordination readiness without creating or
/// refreshing repository, broker, lease, graph, or host state.
pub fn inspect_repository_readiness(repo_hint: &Path) -> ReadinessReport {
    let facts = match certification_facts(repo_hint) {
        Ok(facts) => facts,
        Err(error) => {
            return undeployed_report(format!("repository facts could not be inspected: {error}"));
        }
    };
    let Some(repository) = facts.repository.as_ref() else {
        return undeployed_report(
            "no Git repository was found; readiness can only report undeployed state".into(),
        );
    };
    let root = repository.checkout_root();
    let source_head = repository.source_head().map(str::to_owned);
    let canonical_marker = root.join(CANONICAL_REPOSITORY_MARKER_PATH).is_file();
    let local_marker = root.join(LOCAL_REPOSITORY_MARKER_PATH).is_file()
        || root
            .join(aethyme_enhance::local::LOCAL_MARKER_PATH)
            .is_file();
    let repository_mode = match (canonical_marker, local_marker) {
        (true, false) => RepositoryReadinessMode::Canonical,
        (false, true) => RepositoryReadinessMode::LocalOnly,
        _ => RepositoryReadinessMode::Absent,
    };
    let contract = if canonical_marker ^ local_marker {
        RepositoryContract::capture(root, false).ok()
    } else {
        None
    };
    let deployment_digest = contract
        .as_ref()
        .map(|contract| contract.deployment_state_digest.clone());
    let broker = inspect_broker_state(repository.main_root());
    let gates = inspect_gates(root);
    let preparation = inspect_preparation(root);
    let dimensions = vec![
        deployment_dimension(
            &facts,
            repository_mode,
            canonical_marker,
            local_marker,
            &contract,
        ),
        coordination_dimension(&broker),
        agent_context_dimension(&facts, root),
        validation_dimension(&gates),
        parallel_dimension(&broker, &gates, &preparation),
        graph_dimension(root, source_head.as_deref()),
        upgrade_dimension(repository_mode, &contract),
    ];
    let mut report = ReadinessReport::from_dimensions(
        repository_mode,
        source_head,
        deployment_digest,
        dimensions,
    );
    if let BrokerStateInspection::Ready {
        maintainer_history_state,
        maintainer_history_reason,
        maintainer_advisories,
        ..
    } = broker
    {
        report.maintainer_history_state = maintainer_history_state.into();
        report.maintainer_history_reason = maintainer_history_reason;
        report.maintainer_advisories = maintainer_advisories;
    }
    report
}

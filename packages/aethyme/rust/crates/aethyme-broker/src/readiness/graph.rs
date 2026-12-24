//! The graph and upgrade dimensions.

use super::*;

pub(super) fn graph_dimension(root: &Path, source_head: Option<&str>) -> ReadinessDimension {
    let policy = match GraphIntegrityPolicy::load(root) {
        Ok(policy) => policy,
        Err(error) => {
            return dimension_with(
                ReadinessDimensionId::GraphAvailability,
                ReadinessState::NotReady,
                "graph policy is invalid",
                vec![evidence("graph-policy", error.to_string())],
                Vec::new(),
            );
        }
    };
    if policy.authority == GraphAuthority::Disabled {
        return dimension_with(
            ReadinessDimensionId::GraphAvailability,
            ReadinessState::NotApplicable,
            "graphing is disabled; repository readiness does not require it",
            Vec::new(),
            vec![action(
                "Enroll voluntarily when graph performance is acceptable",
                Some("aethyme deploy --repo . --with-graph"),
            )],
        );
    }
    let Some(head) = source_head else {
        return dimension_with(
            ReadinessDimensionId::GraphAvailability,
            ReadinessState::Unknown,
            "graph freshness cannot be established without a source HEAD",
            Vec::new(),
            Vec::new(),
        );
    };
    let repository = policy.repository.as_deref().unwrap_or("unconfigured");
    let pinned = match read_engine_version(root) {
        Ok(version) => version,
        Err(error) => {
            return stale_graph(format!("engine version pin is unavailable: {error}"));
        }
    };
    let manifest = match std::fs::read(root.join(aethyme_graph_storage::GRAPH_MANIFEST_RELPATH))
        .map_err(|error| error.to_string())
        .and_then(|bytes| GraphAuthorityManifest::decode(&bytes).map_err(|error| error.to_string()))
    {
        Ok(manifest) => manifest,
        Err(error) => return stale_graph(format!("graph manifest is unavailable: {error}")),
    };
    let expected = match GraphAuthorityManifest::build(root, head, repository, &pinned) {
        Ok(expected) => expected,
        Err(error) => {
            return stale_graph(format!("graph fragments could not be verified: {error}"));
        }
    };
    if manifest != expected || pinned != env!("CARGO_PKG_VERSION") {
        return stale_graph(
            "graph manifest, fragments, source tree, or engine version is stale".into(),
        );
    }
    match GraphStore::open_read_only(root).and_then(|store| store.repo_metadata()) {
        Ok(Some(metadata)) if metadata.commit_hash.as_deref() == Some(head) => dimension_with(
            ReadinessDimensionId::GraphAvailability,
            ReadinessState::Ready,
            "verified graph fragments and local query store match source HEAD",
            vec![evidence("graph-source-head", head.to_string())],
            Vec::new(),
        ),
        Ok(_) => stale_graph("the local graph query store is missing or stale".into()),
        Err(error) => stale_graph(format!(
            "the local graph query store is unavailable: {error}"
        )),
    }
}

fn stale_graph(reason: String) -> ReadinessDimension {
    dimension_with(
        ReadinessDimensionId::GraphAvailability,
        ReadinessState::Limited,
        "graphing is enabled but not currently available",
        vec![evidence("graph-status", reason)],
        vec![action(
            "Review graph refresh and materialization",
            Some("aethyme graph status --repo ."),
        )],
    )
}

pub(super) fn upgrade_dimension(
    repository_mode: RepositoryReadinessMode,
    contract: &Option<RepositoryContract>,
) -> ReadinessDimension {
    if repository_mode == RepositoryReadinessMode::Absent {
        return dimension_with(
            ReadinessDimensionId::UpgradeCompatibility,
            ReadinessState::NotApplicable,
            "no deployed repository contract exists",
            Vec::new(),
            Vec::new(),
        );
    }
    match contract
        .as_ref()
        .and_then(|contract| contract.repository_schema)
    {
        Some(schema) if schema == REPOSITORY_SCHEMA_VERSION => dimension_with(
            ReadinessDimensionId::UpgradeCompatibility,
            ReadinessState::Ready,
            "repository deployment schema matches this binary",
            vec![evidence("repository-schema", format!("schema {schema}"))],
            Vec::new(),
        ),
        Some(schema) if schema < REPOSITORY_SCHEMA_VERSION => dimension_with(
            ReadinessDimensionId::UpgradeCompatibility,
            ReadinessState::NotReady,
            "repository deployment must be upgraded before new agent work",
            vec![evidence(
                "repository-schema",
                format!("schema {schema}; binary supports {REPOSITORY_SCHEMA_VERSION}"),
            )],
            vec![action(
                "Review the exact upgrade diff",
                Some("aethyme upgrade plan --repo . --diff"),
            )],
        ),
        Some(schema) => dimension_with(
            ReadinessDimensionId::UpgradeCompatibility,
            ReadinessState::NotReady,
            "repository deployment is newer than this binary",
            vec![evidence(
                "repository-schema",
                format!("schema {schema}; binary supports {REPOSITORY_SCHEMA_VERSION}"),
            )],
            vec![action(
                "Update the Aethyme binary before making changes",
                None,
            )],
        ),
        None => dimension_with(
            ReadinessDimensionId::UpgradeCompatibility,
            ReadinessState::Unknown,
            "repository deployment schema could not be read",
            Vec::new(),
            Vec::new(),
        ),
    }
}

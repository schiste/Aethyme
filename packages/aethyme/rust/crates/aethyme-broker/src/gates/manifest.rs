//! The gate scope manifest and its digest.

use super::*;

/// Load the selection policy from an exact committed head. This keeps the
/// external evaluator independent of dirty or ignored checkout content.
pub fn load_gates_at_commit(
    repo: &GitRepo,
    head: &str,
) -> Result<(String, Vec<Gate>), GateScopeError> {
    let head_sha = repo
        .resolve_ref(head)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "head",
            reference: head.into(),
        })?;
    let text = repo
        .config_toml_at_commit(&head_sha, "gates")?
        .ok_or_else(|| GateScopeError::MissingConfiguration {
            head_sha: head_sha.clone(),
            path: GATES_CONFIG_RELPATH.into(),
        })?;
    Ok((head_sha, parse_gates(&text)?))
}

/// Build the content-free portable manifest consumed by external validators.
pub fn gate_scope_manifest(gates: &[Gate]) -> GateScopeManifest {
    gate_scope_manifest_with_graph(gates, &crate::GraphIntegrityPolicy::default())
}

pub fn gate_scope_manifest_with_graph(
    gates: &[Gate],
    graph_policy: &crate::GraphIntegrityPolicy,
) -> GateScopeManifest {
    let definitions = gates
        .iter()
        .map(|gate| GateScopeDefinition {
            name: gate.name.clone(),
            explicit_only: gate.explicit_only,
            cost: gate.cost,
            triggers: gate.triggers.clone(),
            cache: gate.cache,
            timeout_seconds: gate.timeout_seconds,
            resources: gate.resources.clone(),
            resource_ttl_seconds: gate.resource_ttl_seconds,
            resource_wait_seconds: gate.resource_wait_seconds,
            managed_cache: gate.managed_cache.clone(),
            execution_definition_hash: gate.definition_hash.clone(),
        })
        .collect::<Vec<_>>();
    let semantic_advice = SemanticGateScopeContract {
        mode: "incoming_calls_frontier".into(),
        enforced: false,
        frontier_max_depth: crate::GRAPH_IMPACT_MAX_DEPTH,
        frontier_max_nodes: crate::GRAPH_IMPACT_MAX_NODES,
        result_limit: crate::GRAPH_IMPACT_RESULT_LIMIT,
    };
    let graph_integrity = GraphIntegrityScopeContract {
        authority: graph_policy.authority,
        enforced: graph_policy.enforces_committed_fragments(),
        repository: graph_policy.repository.clone(),
        policy_sha256: graph_policy.digest(),
        checker_version: env!("CARGO_PKG_VERSION").into(),
    };
    let manifest_sha256 =
        gate_scope_manifest_digest(&definitions, &semantic_advice, &graph_integrity);
    GateScopeManifest {
        schema_version: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        manifest_sha256,
        gates: definitions,
        semantic_advice,
        graph_integrity,
    }
}

pub(super) fn gate_scope_manifest_digest(
    definitions: &[GateScopeDefinition],
    semantic_advice: &SemanticGateScopeContract,
    graph_integrity: &GraphIntegrityScopeContract,
) -> String {
    let digest_payload = serde_json::json!({
        "schema_version": GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        "gates": definitions,
        "semantic_advice": semantic_advice,
        "graph_integrity": graph_integrity,
    });
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&digest_payload)
                .expect("gate scope manifest contains only serializable fields")
        )
    )
}

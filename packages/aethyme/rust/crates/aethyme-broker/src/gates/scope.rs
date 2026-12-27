//! Verifying and evaluating the gate scope.

use super::*;

/// Verify a deserialized manifest before an external consumer trusts it.
pub fn verify_gate_scope_manifest(manifest: &GateScopeManifest) -> Result<(), GateScopeError> {
    if manifest.schema_version != GATE_SCOPE_MANIFEST_SCHEMA_VERSION {
        return Err(GateScopeError::UnsupportedManifestSchema {
            actual: manifest.schema_version,
            supported: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        });
    }
    let expected = gate_scope_manifest_digest(
        &manifest.gates,
        &manifest.semantic_advice,
        &manifest.graph_integrity,
    );
    if manifest.manifest_sha256 != expected {
        return Err(GateScopeError::ManifestDigestMismatch);
    }
    Ok(())
}

/// Evaluate the same deterministic path selector used by local gate runs for
/// an exact pair of commits. Ref spellings are resolved and never echoed.
pub fn evaluate_gate_scope(
    repo: &GitRepo,
    gates: &[Gate],
    base: &str,
    head: &str,
) -> Result<GateScopeEvaluation, GateScopeError> {
    evaluate_gate_scope_with_graph(
        repo,
        gates,
        &crate::GraphIntegrityPolicy::default(),
        base,
        head,
    )
}

pub fn evaluate_gate_scope_with_graph(
    repo: &GitRepo,
    gates: &[Gate],
    graph_policy: &crate::GraphIntegrityPolicy,
    base: &str,
    head: &str,
) -> Result<GateScopeEvaluation, GateScopeError> {
    let base_sha = repo
        .resolve_ref(base)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "base",
            reference: base.into(),
        })?;
    let head_sha = repo
        .resolve_ref(head)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "head",
            reference: head.into(),
        })?;
    let mut changed_paths = repo.gate_scope_changed_between(&base_sha, &head_sha)?;
    changed_paths.sort();
    changed_paths.dedup();
    let selected_gates = select_gates(gates, &changed_paths)
        .into_iter()
        .map(|selection| GateScopeSelection {
            gate: selection.gate.name.clone(),
            reason: if selection.triggered_by.is_some() {
                "path_trigger".into()
            } else {
                "always".into()
            },
            triggered_by: selection.triggered_by,
        })
        .collect();
    let manifest = gate_scope_manifest_with_graph(gates, graph_policy);
    Ok(GateScopeEvaluation {
        schema_version: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        manifest_sha256: manifest.manifest_sha256,
        base_sha,
        head_sha,
        changed_paths,
        selected_gates,
        graph_integrity: manifest.graph_integrity,
        semantic_suggestions_enforced: false,
        semantic_suggestions_included: false,
    })
}

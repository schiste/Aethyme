//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn entrypoints_for_task_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    tokens: &[S],
) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
    surface_flow_candidates_from(
        db,
        tokens,
        is_ingress_candidate_kind,
        &[
            EdgeKind::EntrypointFor,
            EdgeKind::Exposes,
            EdgeKind::ForwardsTo,
        ],
        generic_entrypoint_term,
        FLOW_QUERY_LIMIT,
    )
}

pub(in crate::store::redb::graph_store) fn surface_paths_for_behavior_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    tokens: &[S],
) -> Result<Vec<SurfacePathCandidate>, GraphStoreError> {
    let candidates = surface_flow_candidates_from(
        db,
        tokens,
        is_surface_stored_kind,
        &surface_flow_edge_kinds(),
        generic_surface_term,
        FLOW_QUERY_LIMIT,
    )?;
    let mut paths: BTreeMap<String, SurfacePathCandidate> = BTreeMap::new();
    for candidate in candidates {
        let Some(path) = candidate.node.path.clone() else {
            continue;
        };
        paths
            .entry(path.clone())
            .and_modify(|existing| {
                existing.rank += candidate.rank;
                for token in &candidate.matched_tokens {
                    push_unique_string(&mut existing.matched_tokens, token.clone());
                }
                for kind in &candidate.relation_kinds {
                    push_unique_edge_kind(&mut existing.relation_kinds, kind.clone());
                }
                if existing.surfaces.len() < SUBSYSTEM_NODE_LIMIT
                    && !existing
                        .surfaces
                        .iter()
                        .any(|surface| surface.id == candidate.node.id)
                {
                    existing.surfaces.push(candidate.node.clone());
                }
            })
            .or_insert_with(|| SurfacePathCandidate {
                path,
                surfaces: vec![candidate.node],
                matched_tokens: candidate.matched_tokens,
                relation_kinds: candidate.relation_kinds,
                rank: candidate.rank,
            });
    }
    let mut out = paths.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| right.matched_tokens.len().cmp(&left.matched_tokens.len()))
            .then_with(|| left.path.cmp(&right.path))
    });
    out.truncate(FLOW_QUERY_LIMIT);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn credential_flow_candidates_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    tokens: &[S],
) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
    let credential_kinds = credential_edge_kinds();
    let mut candidates = surface_flow_candidates_from(
        db,
        tokens,
        is_credential_candidate_kind,
        &credential_kinds,
        generic_credential_term,
        FLOW_QUERY_LIMIT,
    )?;
    candidates.retain(|candidate| {
        candidate.node.kind == StoredNodeKind::CredentialOperation
            || candidate
                .relation_kinds
                .iter()
                .any(|kind| credential_kinds.contains(kind))
            || candidate
                .matched_tokens
                .iter()
                .any(|token| generic_credential_term(token))
    });
    Ok(candidates)
}

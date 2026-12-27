//! Compacting and comparing text.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_adjacency_candidate_paths(
    store: &ReadOnlyGraphStore,
    seed_ids: &BTreeSet<String>,
    scope: &str,
    roots: &[String],
    source_files: &mut BTreeSet<String>,
    internal_source_files: &mut BTreeSet<String>,
    external_source_files: &mut BTreeSet<String>,
    docs_config_files: &mut BTreeSet<String>,
    degraded_reasons: &mut Vec<String>,
) -> Result<(), String> {
    for seed_id in seed_ids {
        for direction in [NeighborDirection::Incoming, NeighborDirection::Outgoing] {
            let edges = store
                .neighbors(seed_id, direction, None)
                .map_err(|error| format!("redb neighbors failed for {seed_id}: {error}"))?;
            for edge in edges {
                if !is_usage_boundary_seed_edge(&edge.kind) {
                    continue;
                }
                let Some(node) = store
                    .get_node(edge.other.as_str())
                    .map_err(|error| format!("redb get_node failed for {}: {error}", edge.other))?
                else {
                    degraded_reasons.push(format!("redb_adjacency_missing_node:{}", edge.other));
                    continue;
                };
                add_candidate_path_from_node(
                    &node,
                    scope,
                    roots,
                    source_files,
                    internal_source_files,
                    external_source_files,
                    docs_config_files,
                );
            }
        }
    }
    Ok(())
}

fn is_usage_boundary_seed_edge(kind: &EdgeKind) -> bool {
    // Test-to-subject links are useful impact evidence, not runtime usage
    // boundaries; keep them out of this runtime-facing seed set.
    matches!(
        kind,
        EdgeKind::Calls
            | EdgeKind::References
            | EdgeKind::Imports
            | EdgeKind::Documents
            | EdgeKind::Configures
            | EdgeKind::EntrypointFor
            | EdgeKind::Authorizes
            | EdgeKind::Exposes
            | EdgeKind::ForwardsTo
            | EdgeKind::InstallsMiddleware
            | EdgeKind::IssuesCredential
            | EdgeKind::RewritesHeader
            | EdgeKind::StoresCredential
            | EdgeKind::TestedBy
            | EdgeKind::UsesCredential
            | EdgeKind::ValidatesCredential
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_root_candidate_paths(
    repo: &Path,
    store: &ReadOnlyGraphStore,
    scope: &str,
    roots: &[String],
    source_files: &mut BTreeSet<String>,
    internal_source_files: &mut BTreeSet<String>,
    external_source_files: &mut BTreeSet<String>,
    docs_config_files: &mut BTreeSet<String>,
    degraded_reasons: &mut Vec<String>,
) -> Result<(), String> {
    for root in redb_root_prefixes(repo, roots, degraded_reasons) {
        let nodes = redb_nodes_under_path(store, &root, degraded_reasons)?;
        for node in nodes {
            add_candidate_path_from_node(
                &node,
                scope,
                roots,
                source_files,
                internal_source_files,
                external_source_files,
                docs_config_files,
            );
        }
    }
    Ok(())
}

fn add_candidate_path_from_node(
    node: &StoredNode,
    scope: &str,
    roots: &[String],
    source_files: &mut BTreeSet<String>,
    internal_source_files: &mut BTreeSet<String>,
    external_source_files: &mut BTreeSet<String>,
    docs_config_files: &mut BTreeSet<String>,
) {
    if let Some(path) = source_scan_path(node) {
        if is_inside_boundary(&path, scope) {
            internal_source_files.insert(path.clone());
            source_files.insert(path);
        } else if path_is_under_roots(&path, roots) && !is_excluded_relative_path(&path) {
            external_source_files.insert(path.clone());
            source_files.insert(path);
        }
    }
    if let Some(path) = docs_config_scan_path(node)
        && !is_inside_boundary(&path, scope)
        && path_is_under_roots(&path, roots)
        && !is_excluded_relative_path(&path)
    {
        docs_config_files.insert(path);
    }
}

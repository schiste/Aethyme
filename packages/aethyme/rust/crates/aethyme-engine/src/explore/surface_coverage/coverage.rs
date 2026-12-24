//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn surface_flow_coverage(
    repo: &Path,
    fragments_path: &Path,
) -> serde_json::Value {
    let source_paths = collect_surface_flow_paths(repo, false);
    let indexed_paths = collect_surface_flow_paths(fragments_path, true);
    let semantic_hits = collect_surface_flow_semantic_hits(fragments_path, &indexed_paths);
    let indexed_languages = indexed_languages_from_graph_paths(&indexed_paths);
    let indexed_frameworks = indexed_frameworks_from_graph_paths(&indexed_paths, &semantic_hits);
    let source_truncated = source_paths.len() >= SURFACE_FLOW_MAX_SCANNED_PATHS;
    let indexed_truncated = indexed_paths.len() >= SURFACE_FLOW_MAX_SCANNED_PATHS;
    let mut coverage = serde_json::Map::new();
    let mut missing_expected_surfaces = Vec::new();
    let mut covered_count = 0usize;
    let mut source_present_count = 0usize;

    for spec in SURFACE_COVERAGE_SPECS {
        let source_matches = matching_paths(&source_paths, spec.patterns);
        let path_indexed_matches = matching_paths(&indexed_paths, spec.patterns);
        let semantic_matches = semantic_path_matches(&semantic_hits, spec.semantic_terms);
        let source_present = !source_matches.is_empty();
        let path_indexed = !path_indexed_matches.is_empty();
        let semantic_required = !spec.semantic_terms.is_empty();
        let semantic_indexed = !semantic_matches.is_empty();
        let indexed = if semantic_required {
            semantic_indexed
        } else {
            path_indexed
        };
        let indexed_matches = if semantic_required {
            &semantic_matches
        } else {
            &path_indexed_matches
        };
        let unindexed_source_matches = if source_present && semantic_required && !semantic_indexed {
            source_matches.clone()
        } else {
            unindexed_source_paths(&source_matches, indexed_matches)
        };
        let source_hints = capped_path_hints(&source_matches);
        let indexed_hints = capped_path_hints(indexed_matches);
        let path_indexed_hints = capped_path_hints(&path_indexed_matches);
        let semantic_hints = capped_path_hints(&semantic_matches);
        let unindexed_source_hints = capped_path_hints(&unindexed_source_matches);
        let status = match (source_present, indexed) {
            (true, true) if unindexed_source_hints.is_empty() => {
                covered_count += 1;
                "covered"
            }
            (true, true) => {
                missing_expected_surfaces.push(serde_json::json!({
                    "surface_type": spec.key,
                    "label": spec.label,
                    "reason": if semantic_required {
                        "some source paths suggest this Surface/Flow family and some semantic graph evidence exists, but other source paths have no matching semantic Surface/Flow node/edge evidence"
                    } else {
                        "some source paths suggest this family, but matching graph fragments/index shards were not found for those source paths"
                    },
                    "source_path_hints": unindexed_source_hints.clone(),
                }));
                "partially_indexed"
            }
            (true, false) => {
                missing_expected_surfaces.push(serde_json::json!({
                    "surface_type": spec.key,
                    "label": spec.label,
                    "reason": if semantic_required && path_indexed {
                        "source paths and path fragments exist for this Surface/Flow family, but explicit semantic Surface/Flow node/edge evidence is missing"
                    } else if semantic_required {
                        "source paths suggest this Surface/Flow family, but graph fragments/index shards do not contain explicit semantic Surface/Flow node/edge evidence"
                    } else {
                        "source paths suggest this family, but graph fragments/index shards do not contain matching paths"
                    },
                    "source_path_hints": source_hints.clone(),
                }));
                "source_present_not_indexed"
            }
            (false, true) => "indexed_without_source_hint",
            (false, false) => "not_detected",
        };
        if source_present {
            source_present_count += 1;
        }
        coverage.insert(
            spec.key.to_string(),
            serde_json::json!({
                "label": spec.label,
                "source_present": source_present,
                "indexed": indexed,
                "path_indexed": path_indexed,
                "semantic_required": semantic_required,
                "semantic_indexed": semantic_indexed,
                "status": status,
                "source_path_hints": source_hints,
                "indexed_path_hints": indexed_hints,
                "path_indexed_hints": path_indexed_hints,
                "semantic_path_hints": semantic_hints,
                "unindexed_source_path_hints": unindexed_source_hints,
            }),
        );
    }

    let status = if !fragments_path.is_dir() {
        "unknown"
    } else if !missing_expected_surfaces.is_empty() {
        "partial"
    } else if covered_count > 0 {
        "covered"
    } else {
        "no_surface_signals"
    };

    serde_json::json!({
        "schema_version": SURFACE_FLOW_COVERAGE_SCHEMA_VERSION,
        "status": status,
        "source_of_truth": "graph_fragments",
        "derived_query_artifact": "redb_graph_store",
        "source_path_count_scanned": source_paths.len(),
        "indexed_path_count_scanned": indexed_paths.len(),
        "semantic_fragment_hit_count": semantic_hits.len(),
        "source_scan_truncated": source_truncated,
        "indexed_scan_truncated": indexed_truncated,
        "indexed_languages": indexed_languages,
        "indexed_frameworks": indexed_frameworks,
        "surface_type_count": SURFACE_COVERAGE_SPECS.len(),
        "source_present_surface_count": source_present_count,
        "covered_surface_count": covered_count,
        "coverage": coverage,
        "missing_expected_surfaces": missing_expected_surfaces,
    })
}

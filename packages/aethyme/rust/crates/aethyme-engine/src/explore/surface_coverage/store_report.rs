//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn graph_store_observability(repo: &Path) -> serde_json::Value {
    let store_path = GraphStore::final_path(repo);
    let fragments_path = repo.join(".aethyme").join("graph");
    let store_modified = modified_unix_secs(&store_path);
    let newest_fragment = newest_fragment_modified_unix_secs(&fragments_path);

    // Freshness is decided by comparing the commit the store was
    // materialized from against the repository's current HEAD.
    //
    // The previous check compared the store's mtime against the newest
    // fragment's mtime at one-second granularity, and only against the
    // newest fragment. It reported `stale: false` for a store that was
    // in fact one commit behind: the store had simply been written
    // after the fragments, which is true whenever the fragments have
    // not changed since. A mtime comparison cannot detect "HEAD moved
    // but the fragments were not regenerated", which is the exact
    // situation this field is supposed to warn about.
    let indexed_commit = read_store_commit(&store_path);
    let head_commit = read_head_commit(repo);
    let stale = match (indexed_commit.as_deref(), head_commit.as_deref()) {
        (Some(indexed), Some(head)) => Some(indexed != head),
        // Without both hashes the honest answer is "unknown", not
        // "fresh". Reporting `fresh` from absent evidence is what made
        // the old heuristic actively misleading.
        (Some(_), None) | (None, Some(_)) | (None, None) => None,
    };
    let status = match stale {
        Some(true) => "stale",
        Some(false) => "fresh",
        None if store_path.is_file() => "unknown",
        None => "missing",
    };

    let graph_store = serde_json::json!({
        "backend": "redb",
        "status": status,
        "exists": store_path.is_file(),
        "fragments_exist": fragments_path.is_dir(),
        "stale": stale,
        "indexed_commit": indexed_commit,
        "head_commit": head_commit,
        "store_modified_unix": store_modified,
        "newest_fragment_modified_unix": newest_fragment,
        "freshness_basis": "indexed_commit_vs_head",
    });
    let surface_flow_graph = surface_flow_coverage(repo, &fragments_path);
    let completeness = surface_flow_graph
        .get("coverage")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let indexed_languages = surface_flow_graph
        .get("indexed_languages")
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    let indexed_frameworks = surface_flow_graph
        .get("indexed_frameworks")
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    let missing_expected_surfaces = surface_flow_graph
        .get("missing_expected_surfaces")
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));

    serde_json::json!({
        "graph_store": graph_store,
        "graph_freshness": {
            "backend": "redb",
            "status": status,
            // `fresh` is a positive claim about currency. Only make it
            // when the commit comparison actually established it;
            // "unknown" must not be rounded up to "fresh".
            "fresh": status == "fresh",
            "exists": store_path.is_file(),
            "fragments_exist": fragments_path.is_dir(),
            "stale": stale,
            "indexed_commit": indexed_commit,
            "head_commit": head_commit,
            "freshness_basis": "indexed_commit_vs_head",
            "store_modified_unix": store_modified,
            "newest_fragment_modified_unix": newest_fragment,
            "source_of_truth": "graph_fragments",
            "derived_query_artifact": "redb_graph_store",
        },
        "surface_flow_graph": surface_flow_graph,
        "graph_completeness_by_surface_type": completeness,
        "indexed_languages": indexed_languages,
        "indexed_frameworks": indexed_frameworks,
        "missing_expected_surfaces": missing_expected_surfaces,
    })
}

//! Blast radius and activation.

use super::*;

pub fn inspect_brief(map: &RepositoryMap) -> String {
    let overview = build_repo_overview(map, &repo_overview_seed(map));
    format!(
        "{{\"snapshot\":{},\"signals\":{},\"areas\":[{}],\"entrypoints\":{},\"key_configs\":{}}}",
        repo_snapshot_compact(&map.snapshot),
        graph_signals(&crate::graph::signals::evaluate_graph_signals(map)),
        map.areas.iter().map(area).collect::<Vec<_>>().join(","),
        string_array(&overview.entrypoints),
        string_array(&overview.key_configs),
    )
}

pub fn inspect_structure(map: &RepositoryMap) -> String {
    let overview = build_repo_overview(map, &repo_overview_seed(map));
    let compact_files = map
        .files
        .iter()
        .map(|f| {
            format!(
                "{{\"path\":{},\"role\":{},\"area_id\":{}}}",
                string(&f.path),
                string(file_role(&f.role)),
                f.area_id
                    .as_deref()
                    .map(string)
                    .unwrap_or_else(|| "null".to_string()),
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"snapshot\":{},\"signals\":{},\"areas\":[{}],\"files\":[{}],\"configs\":[{}],\"docs\":[{}],\"entrypoints\":{},\"key_configs\":{}}}",
        repo_snapshot_compact(&map.snapshot),
        graph_signals(&crate::graph::signals::evaluate_graph_signals(map)),
        map.areas.iter().map(area).collect::<Vec<_>>().join(","),
        compact_files,
        map.configs.iter().map(config).collect::<Vec<_>>().join(","),
        map.docs.iter().map(doc).collect::<Vec<_>>().join(","),
        string_array(&overview.entrypoints),
        string_array(&overview.key_configs),
    )
}

pub fn build_profile(profile: &RepositoryBuildProfile) -> String {
    format!(
        "{{\"total_duration_ms\":{},\"stages\":[{}],\"counts\":{{\"repo_files\":{},\"source_files\":{},\"doc_files\":{},\"config_files\":{},\"areas\":{},\"directories\":{},\"classes\":{},\"functions\":{},\"docs\":{},\"configs\":{},\"graph_nodes\":{},\"graph_edges\":{},\"graph_annotations\":{}}},\"cache\":{{\"hits\":{},\"misses\":{}}}}}",
        profile.total_duration_ms,
        profile
            .stages
            .iter()
            .map(|stage| {
                format!(
                    "{{\"name\":{},\"duration_ms\":{}}}",
                    string(&stage.name),
                    stage.duration_ms
                )
            })
            .collect::<Vec<_>>()
            .join(","),
        profile.repo_files,
        profile.source_files,
        profile.doc_files,
        profile.config_files,
        profile.areas,
        profile.directories,
        profile.classes,
        profile.functions,
        profile.docs,
        profile.configs,
        profile.graph_nodes,
        profile.graph_edges,
        profile.graph_annotations,
        profile.cache_hits,
        profile.cache_misses,
    )
}

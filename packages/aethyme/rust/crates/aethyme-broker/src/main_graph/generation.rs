//! Building one generation.

use super::*;

pub(super) fn build_generation(
    locator: &Locator,
    tracking_ref: &str,
    commit: &str,
    request: BuildRequest,
    started: Instant,
) -> Result<BuildReport, String> {
    let entries = {
        let _span = phase_telemetry::span("main_graph_build_snapshot");
        snapshot(&locator.main_root, commit)?
    };

    let previous = {
        let _span = phase_telemetry::span("main_graph_build_load_previous");
        MainGraph::load_current(&locator.root).ok().flatten()
    };
    let now = crate::clock::epoch_ms();
    let mut chain = 0;
    let mut last_full_ms = now;
    let mut base_commit = None;
    let mut force_full = request.full;
    let mut previous_map: Option<&ImportMap> = None;
    if let Some((graph, map)) = &previous {
        base_commit = Some(graph.meta.commit.clone());
        chain = graph.meta.incremental_chain.saturating_add(1);
        last_full_ms = graph.meta.last_full_build_ms;
        let stale = now.saturating_sub(last_full_ms) > ms_i64(FULL_REBUILD_AGE);
        if chain > MAX_INCREMENTAL_CHAIN || stale || graph.meta.engine_version != engine_version() {
            force_full = true;
        }
        previous_map = Some(map);
    }

    let mut reader = CatFile::spawn(&locator.main_root)?;
    let options = BuildOptions {
        force_full,
        ..BuildOptions::default()
    };
    let (map, stats) = build_import_map(entries, previous_map, &options, &mut reader)?;
    drop(reader);
    record_build_phases(&stats);

    let incremental = stats.incremental;
    if !incremental {
        chain = 0;
        last_full_ms = crate::clock::epoch_ms();
    }
    let mut phases_ms = std::collections::BTreeMap::new();
    phases_ms.insert("read".to_string(), millis(stats.read));
    phases_ms.insert("extract".to_string(), millis(stats.extract));
    phases_ms.insert("resolve".to_string(), millis(stats.resolve));
    let meta = MainGraphMeta {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        commit: commit.to_string(),
        tracking_ref: tracking_ref.to_string(),
        built_at_ms: crate::clock::epoch_ms(),
        engine_version: engine_version(),
        files: stats.files,
        parsed_files: stats.parsed_files,
        edges: stats.edges,
        unresolved_local: stats.unresolved_local,
        incremental,
        base_commit: incremental.then_some(base_commit).flatten(),
        files_reparsed: stats.files_reparsed,
        incremental_chain: chain,
        last_full_build_ms: last_full_ms,
        phases_ms: phases_ms.clone(),
        coverage: stats.coverage.clone(),
    };
    let published = {
        // Encoding happens inside the publish; this span covers encode, write,
        // fsync, rename and prune.
        let _span = phase_telemetry::span("main_graph_build_swap");
        publish_generation(&locator.root, &meta, &map)
            .map_err(|error| format!("cannot publish the generation: {error}"))?
    };
    let encoded_bytes = published.map_bytes;
    phase_telemetry::add(
        if incremental {
            "main_graph_build_incremental"
        } else {
            "main_graph_build_full"
        },
        Duration::ZERO,
    );
    phase_telemetry::attach(
        "main_graph_build",
        serde_json::json!({
            "files": stats.files,
            "parsed_files": stats.parsed_files,
            "files_reparsed": stats.files_reparsed,
            "files_reused": stats.files_reused,
            "edges": stats.edges,
            "unresolved_local": stats.unresolved_local,
            "data_edges": stats.data_edges,
            "incremental": incremental,
            "full_reason": stats.full_reason,
            "generation_bytes": encoded_bytes,
        }),
    );
    Ok(BuildReport {
        outcome: Outcome::Built,
        reason: None,
        commit: Some(commit.to_string()),
        incremental,
        full_reason: stats.full_reason.map(str::to_string),
        files: stats.files,
        parsed_files: stats.parsed_files,
        files_reparsed: stats.files_reparsed,
        edges: stats.edges,
        unresolved_local: stats.unresolved_local,
        phases_ms,
        elapsed_ms: millis(started.elapsed()),
        generation_bytes: encoded_bytes,
        graph_root: locator.root.clone(),
    })
}

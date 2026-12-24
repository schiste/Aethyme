//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn list_areas_from<D: ReadableDatabase>(
    db: &D,
    depth: Option<u32>,
) -> Result<Vec<AreaNode>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_table(AREAS)?;
    let mut out = Vec::new();
    for entry in t.iter()? {
        let (_, value) = entry?;
        let area: AreaNode = bincode::deserialize(value.value())?;
        if let Some(d) = depth
            && area_depth(&area) != d
        {
            continue;
        }
        out.push(area);
    }
    // Stable sort by depth then path_prefix so callers don't see redb's
    // iteration order (which is sorted-by-key but the keys are structured
    // IDs, not path_prefixes).
    out.sort_by(|a, b| {
        area_depth(a)
            .cmp(&area_depth(b))
            .then_with(|| a.path_prefix.cmp(&b.path_prefix))
    });
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn overview_from<D: ReadableDatabase>(
    db: &D,
    area_limit: usize,
    entrypoint_limit: usize,
    risk_limit: usize,
) -> Result<Overview, GraphStoreError> {
    let repo = repo_metadata_from(db)?;

    // Top areas at depth 1, in path_prefix order.
    let mut areas = list_areas_from(db, Some(1))?;
    areas.truncate(area_limit);

    // Entrypoints: scan EDGES_OUT once, collect distinct sources whose
    // adjacency carries kind = EntrypointFor. O(E) but no per-file lookups.
    // Resolve src node_id → file path via FILES so the output matches what
    // surreal returned.
    let entrypoint_paths = {
        let txn = db.begin_read()?;
        let edges = txn.open_multimap_table(EDGES_OUT)?;
        let files = txn.open_table(FILES)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut paths = Vec::new();
        'outer: for kv in edges.iter()? {
            let (key, values) = kv?;
            let src = key.value().to_string();
            let mut has_entrypoint = false;
            for v in values {
                let row = v?;
                let rec: AdjacencyRecord = bincode::deserialize(row.value())?;
                if matches!(rec.kind, EdgeKind::EntrypointFor) {
                    has_entrypoint = true;
                    break;
                }
            }
            if !has_entrypoint || !seen.insert(src.clone()) {
                continue;
            }
            let Some(blob) = files.get(src.as_str())? else {
                continue;
            };
            let file: FileNode = bincode::deserialize(blob.value())?;
            paths.push(file.path);
            if paths.len() >= entrypoint_limit {
                break 'outer;
            }
        }
        paths
    };

    // Risks: collect from RISK_FLAGS multimap, sort by level desc, truncate.
    let risks = {
        let txn = db.begin_read()?;
        let t = txn.open_multimap_table(RISK_FLAGS)?;
        let mut all = Vec::new();
        for kv in t.iter()? {
            let (_, values) = kv?;
            for v in values {
                let row = v?;
                let risk: RiskFlag = bincode::deserialize(row.value())?;
                all.push(risk);
            }
        }
        all.sort_by(|a, b| b.level.cmp(&a.level));
        all.truncate(risk_limit);
        all
    };

    Ok(Overview {
        repo,
        areas,
        entrypoint_paths,
        risks,
    })
}

pub(in crate::store::redb::graph_store) fn overview_v2_from<D: ReadableDatabase>(
    db: &D,
    limits: OverviewV2Limits,
) -> Result<OverviewV2, GraphStoreError> {
    let overview = overview_from(
        db,
        limits.area_limit,
        limits.entrypoint_limit,
        limits.risk_limit,
    )?;
    Ok(OverviewV2 {
        repo: overview.repo,
        repository: read_repository_from(db)?,
        areas: overview.areas,
        directories: list_directories_from(db, limits.directory_limit)?,
        entrypoint_paths: overview.entrypoint_paths,
        risks: overview.risks,
        files: list_files_from(db, limits.file_limit)?,
        functions: list_functions_from(db, limits.function_limit)?,
        classes: list_classes_from(db, limits.class_limit)?,
        docs: list_docs_from(db, limits.doc_limit)?,
        configs: list_configs_from(db, limits.config_limit)?,
        surfaces: list_surfaces_from(db, limits.surface_limit)?,
        unresolved: list_unresolved_from(db, limits.unresolved_limit)?,
    })
}

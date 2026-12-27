//! Removing artifacts of files that are no longer indexed.

use super::*;

/// Read the source paths recorded by the previous index pass.
///
/// `units.ndjson` names every indexed path, so it is the indexer's own
/// record of what it owns. Reading it must happen *before* this pass
/// rewrites it, which is why the caller captures the set up front.
pub(in crate::pipeline) fn previously_indexed_paths(
    repo_root: &std::path::Path,
) -> std::collections::HashSet<String> {
    let mut paths = std::collections::HashSet::new();
    let Ok(contents) = std::fs::read_to_string(repo_root.join(".aethyme/graph/units.ndjson"))
    else {
        return paths;
    };
    for line in contents.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(source) = value.get("path").and_then(|v| v.as_str()) {
            paths.insert(source.to_string());
        }
    }
    paths
}

/// True for a relative path made only of ordinary components, which
/// therefore stays inside whatever directory it is joined onto.
fn is_contained_relative_path(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

/// Reclaim deleted sources' fragments and obsolete module shards.
/// Keep hand-placed artifacts outside the indexer's ownership record.
pub(in crate::pipeline) fn prune_stale_artifacts(
    repo_root: &std::path::Path,
    previously_indexed: &std::collections::HashSet<String>,
    currently_indexed: &std::collections::HashSet<String>,
    shards_written: &[PathBuf],
) -> std::io::Result<Vec<PathBuf>> {
    aethyme_graph_storage::ensure_isolated_graph_write(repo_root)?;
    let graph_root = repo_root.join(".aethyme").join("graph");
    let mut removed = Vec::new();
    let mut stale_modules = std::collections::HashSet::new();

    for source_path in previously_indexed.difference(currently_indexed) {
        // The record is committed alongside the fragments, so it is
        // repository-controlled: a `..` or absolute path would aim the
        // removal below outside the graph directory.
        if !is_contained_relative_path(source_path) {
            continue;
        }
        let fragment = graph_root.join(format!("{source_path}.bin"));
        aethyme_graph_storage::write_guard::ensure_graph_write_target(repo_root, &fragment)?;
        // Preserve the previous ownership record on refusal. Otherwise the
        // next refresh can no longer identify this fragment for cleanup.
        match std::fs::remove_file(&fragment) {
            Ok(()) => removed.push(fragment.clone()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        stale_modules.insert(crate::linker::synthesize_module_name(source_path));
        // Drop the now-empty source directory so the tree does not
        // accumulate one empty directory per deleted file.
        let mut parent = fragment.parent().map(Path::to_path_buf);
        while let Some(directory) = parent {
            aethyme_graph_storage::write_guard::ensure_graph_write_target(repo_root, &directory)?;
            if directory == graph_root || std::fs::remove_dir(&directory).is_err() {
                break;
            }
            parent = directory.parent().map(Path::to_path_buf);
        }
    }

    let emitted: std::collections::HashSet<_> = shards_written.iter().collect();
    let entries = match std::fs::read_dir(graph_root.join("_index")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if emitted.contains(&path)
            || path.extension().and_then(|v| v.to_str()) != Some("ndjson")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        // Direct indexing without a revision writes no units.ndjson. In
        // that case the shard itself must identify a still-indexed file.
        if !stale_modules.contains(stem)
            && !belongs_to_current_source(repo_root, stem, currently_indexed)
        {
            continue;
        }
        aethyme_graph_storage::write_guard::ensure_graph_write_target(repo_root, &path)?;
        std::fs::remove_file(&path)?;
        removed.push(path);
    }

    Ok(removed)
}

fn belongs_to_current_source(
    repo_root: &Path,
    module: &str,
    currently_indexed: &std::collections::HashSet<String>,
) -> bool {
    aethyme_graph_storage::read_index_shard(repo_root, module).is_ok_and(|records| {
        !records.is_empty()
            && records.iter().all(|record| {
                record.module.as_ref() == module
                    && currently_indexed.contains(record.file.as_ref())
                    && crate::linker::synthesize_module_name(&record.file) == module
            })
    })
}

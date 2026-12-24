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

/// Delete artifacts belonging to source paths this pass no longer indexes.
///
/// Deletion is driven by the previous run's own record rather than by
/// scanning the tree for anything that looks like an artifact, so the
/// set to reclaim is exactly `previously indexed − currently indexed`.
/// That is precise: a hand-placed `.bin` next to the generated ones is
/// not in the record and is never touched.
pub(in crate::pipeline) fn prune_stale_artifacts(
    repo_root: &std::path::Path,
    previously_indexed: &std::collections::HashSet<String>,
    currently_indexed: &std::collections::HashSet<String>,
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
        if fragment.is_file() && std::fs::remove_file(&fragment).is_ok() {
            removed.push(fragment.clone());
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

    // Remove index shards for modules that no longer exist, so symbols
    // from a deleted file cannot survive in the symbol index and keep
    // resolving as if they were live.
    let current_modules: std::collections::HashSet<String> = currently_indexed
        .iter()
        .map(|path| crate::linker::synthesize_module_name(path))
        .collect();
    if let Ok(entries) = std::fs::read_dir(graph_root.join("_index")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|v| v.to_str()) != Some("ndjson") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            if current_modules.contains(stem) || !stale_modules.contains(stem) {
                continue;
            }
            aethyme_graph_storage::write_guard::ensure_graph_write_target(repo_root, &path)?;
            if std::fs::remove_file(&path).is_ok() {
                removed.push(path);
            }
        }
    }

    Ok(removed)
}

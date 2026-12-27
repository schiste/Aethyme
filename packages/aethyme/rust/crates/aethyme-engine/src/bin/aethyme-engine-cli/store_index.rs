//! Writing a map into the graph store.

use super::*;

pub(super) fn index_to_store(
    repo_root: &std::path::Path,
    map: &RepositoryMap,
    profiler: &mut StageProfiler,
    compact: bool,
    disposable_fast: bool,
) -> Result<(), String> {
    use aethyme_engine::store::redb::graph_store::{
        self as gs, GraphStore, IndexDurability, RepoMetadata,
    };

    let canonical = repo_root.canonicalize().map_err(|e| e.to_string())?;
    if let Some(incompatible) = GraphStore::detect_incompatible_file_format(&canonical) {
        eprintln!(
            "Existing Redb graph store uses old redb file format v{}: {}",
            incompatible.found_redb_format,
            incompatible.path.display()
        );
        eprintln!(
            "Deleting graph_store.redb and regenerating it from .aethyme/graph fragments; fragments are untouched."
        );
    }
    // reset() = delete file + recreate. Mirrors what surreal's REMOVE DATABASE
    // gave us: every index pass starts from a clean slate.
    if disposable_fast {
        eprintln!(
            "Using disposable-fast Redb index mode: bulk commits are non-durable; \
             graph_store.redb is replaced only after the final durable metadata commit."
        );
    }
    let mut store = profiler.stage("redb_reset_open", || {
        if disposable_fast {
            GraphStore::reset_staging(&canonical).map_err(|e| e.to_string())
        } else {
            GraphStore::reset(&canonical).map_err(|e| e.to_string())
        }
    })?;

    let durability = if disposable_fast {
        IndexDurability::None
    } else {
        IndexDurability::Immediate
    };
    let mut session = profiler.stage("redb_begin_index", || {
        store
            .begin_index_with_durability(durability)
            .map_err(|e| e.to_string())
    })?;

    let mut file_ok = 0usize;
    let mut file_errors = 0usize;
    profiler.stage("redb_node_writes", || -> Result<(), String> {
        let repo_name = map.snapshot.repo_name();
        let repository = RepositoryNode::new(&repo_name, &map.snapshot.root);
        gs::insert_repository(&mut session, &repository).map_err(|e| e.to_string())?;
        eprintln!("  repositories: 1");

        // Areas
        for area in &map.areas {
            gs::insert_area(&mut session, area).map_err(|e| e.to_string())?;
        }
        eprintln!("  areas: {}", map.areas.len());

        for directory in &map.directories {
            gs::insert_directory(&mut session, directory).map_err(|e| e.to_string())?;
        }
        eprintln!("  directories: {}", map.directories.len());

        // Files
        for file in &map.files {
            if let Err(e) = gs::insert_file(&mut session, file) {
                if file_errors < 3 {
                    eprintln!(
                        "  file error: {} (area={:?}): {}",
                        &file.path, &file.area_id, e
                    );
                }
                file_errors += 1;
            } else {
                file_ok += 1;
            }
        }
        eprintln!(
            "  files: {} ok, {} errors (of {} total)",
            file_ok,
            file_errors,
            map.files.len()
        );

        for class in &map.classes {
            gs::insert_class(&mut session, class).map_err(|e| e.to_string())?;
        }
        eprintln!("  classes: {}", map.classes.len());

        for function in &map.functions {
            gs::insert_function(&mut session, function).map_err(|e| e.to_string())?;
        }
        eprintln!("  functions: {}", map.functions.len());

        for surface in &map.surfaces {
            gs::insert_surface(&mut session, surface).map_err(|e| e.to_string())?;
        }
        eprintln!("  surfaces: {}", map.surfaces.len());

        for doc in &map.docs {
            gs::insert_doc(&mut session, doc).map_err(|e| e.to_string())?;
        }
        eprintln!("  docs: {}", map.docs.len());

        for config in &map.configs {
            gs::insert_config(&mut session, config).map_err(|e| e.to_string())?;
        }
        eprintln!("  configs: {}", map.configs.len());

        for unresolved in &map.unresolved {
            gs::insert_unresolved(&mut session, unresolved).map_err(|e| e.to_string())?;
        }
        eprintln!("  unresolved: {}", map.unresolved.len());
        Ok(())
    })?;

    let mut edge_errors = 0usize;
    let mut edge_ok = 0usize;
    profiler.stage("redb_edge_writes", || -> Result<(), String> {
        for edge in &map.edges {
            let from = edge.from.as_str();
            let to = edge.to.as_str();
            if let Err(e) = gs::insert_edge(&mut session, edge) {
                if edge_errors < 5 {
                    eprintln!(
                        "  edge error: {} -> {} ({:?}): {}",
                        &from[..from.len().min(50)],
                        &to[..to.len().min(50)],
                        edge.kind,
                        e
                    );
                }
                edge_errors += 1;
            } else {
                edge_ok += 1;
            }
        }
        eprintln!(
            "  edges: {} ok, {} errors (of {} total)",
            edge_ok,
            edge_errors,
            map.edges.len()
        );
        Ok(())
    })?;

    profiler.stage("redb_risk_writes", || -> Result<(), String> {
        for risk in &map.risk_flags {
            gs::insert_risk(&mut session, risk).map_err(|e| e.to_string())?;
        }
        eprintln!("  risks: {}", map.risk_flags.len());
        Ok(())
    })?;

    profiler.stage("redb_commit", || {
        session.commit().map_err(|e| e.to_string())
    })?;

    // Repo metadata — outside the IndexSession because it's a one-shot
    // META write and we want it persisted only after the bulk load succeeded.
    profiler.stage("metadata_write", || {
        fail_metadata_write_for_test()?;
        let commit = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&canonical)
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string());
        let indexed_at_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        store
            .set_repo_metadata(&RepoMetadata {
                root_path: canonical.to_string_lossy().to_string(),
                commit_hash: commit,
                indexed_at_unix,
                file_count: map.files.len() as u64,
                languages: map.snapshot.languages.clone(),
            })
            .map_err(|e| e.to_string())
    })?;

    let db_path = GraphStore::final_path(&canonical);
    let active_db_path = store.path().to_path_buf();
    if compact {
        let before = file_size_bytes(&active_db_path)?;
        eprintln!("Compacting redb graph store...");
        let compacted = profiler.stage("redb_compact", || {
            store.compact().map_err(|e| e.to_string())
        })?;
        // Drop before stat so the reported size is what later processes see.
        drop(store);
        let after = file_size_bytes(&active_db_path)?;
        let delta = after as i128 - before as i128;
        let delta_pct = if before == 0 {
            0.0
        } else {
            (delta as f64 / before as f64) * 100.0
        };
        let (size_word, size_delta) = if delta <= 0 {
            ("saved", (-delta) as u128)
        } else {
            ("grew", delta as u128)
        };
        eprintln!(
            "  compacted: {compacted}; size: {before} -> {after} bytes \
             ({size_word} {size_delta}, delta {delta_pct:+.1}%)"
        );
    } else {
        drop(store);
    }
    if disposable_fast {
        profiler.stage("redb_publish", || {
            GraphStore::publish_staging(&canonical).map_err(|e| e.to_string())
        })?;
    }
    eprintln!("Store written to: {}", db_path.display());
    Ok(())
}

fn file_size_bytes(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|meta| meta.len())
        .map_err(|e| format!("stat {}: {e}", path.display()))
}

#[cfg(debug_assertions)]
fn fail_metadata_write_for_test() -> Result<(), String> {
    if std::env::var("AETHYME_TEST_FAIL_REDB_METADATA_WRITE").as_deref() == Ok("1") {
        return Err("test-injected redb metadata write failure".to_string());
    }
    Ok(())
}

#[cfg(not(debug_assertions))]
fn fail_metadata_write_for_test() -> Result<(), String> {
    Ok(())
}

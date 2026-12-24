//! Which cache entries environments still use.

use super::{CACHE_GC_MAX_USE_BYTES, CACHE_GC_MAX_USE_PATHS, CacheUses, USES_FILE};
use crate::environments::compile::CompiledEnvironment;
use crate::environments::store::EnvironmentStore;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Every entry a live environment uses. Fails closed: when the store
/// cannot be read, or a live environment with cacheable components has
/// no readable use record, nobody can say what is safe to evict.
pub(super) fn entries_in_use(
    store: &EnvironmentStore,
    root: &Path,
) -> Result<Vec<PathBuf>, String> {
    let records = store.list(None).map_err(|error| error.to_string())?;
    let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for record in records
        .iter()
        .filter(|record| record.phase.retains_worktree())
    {
        if !snapshot_uses_cache(&record.snapshot) {
            continue;
        }
        let directory = root.join(&record.env_id);
        let Some(bytes) = std::fs::read(directory.join(USES_FILE)).ok() else {
            return Err(format!(
                "cannot tell which cache entries {} uses",
                record.env_id
            ));
        };
        let uses: CacheUses = serde_json::from_slice(&bytes).map_err(|error| {
            format!("cache use record for {} is invalid: {error}", record.env_id)
        })?;
        for entry in uses.entries {
            if !entry.is_absolute() {
                return Err(format!(
                    "cache use record for {} contains a non-absolute path",
                    record.env_id
                ));
            }
            match std::fs::canonicalize(&entry) {
                Ok(path) => {
                    entries.push(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "cannot resolve cache use {} for {}: {error}",
                        entry.display(),
                        record.env_id
                    ));
                }
            }
        }
    }
    Ok(entries)
}

fn snapshot_uses_cache(snapshot: &CompiledEnvironment) -> bool {
    snapshot.components.iter().any(|component| {
        component.commands.template.is_some()
            || (component.commands.build.is_some() && !component.cache_inputs.is_empty())
    })
}

pub(super) fn entries_in_use_until(
    store: &EnvironmentStore,
    root: &Path,
    deadline: Option<Instant>,
) -> Result<HashSet<PathBuf>, String> {
    let records = store
        .cache_gc_records(deadline)
        .map_err(|error| error.to_string())?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("cache-use inspection exceeded its bounded deadline".into());
    }
    let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("cache-use inspection exceeded its bounded deadline".into());
    }
    let mut entries = HashSet::new();
    let mut use_record_bytes = 0_usize;
    let mut use_paths = 0_usize;
    for record in records.iter().filter(|r| r.phase.retains_worktree()) {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("cache-use inspection exceeded its bounded deadline".into());
        }
        if !snapshot_uses_cache(&record.snapshot) {
            continue;
        }
        let directory = root.join(&record.env_id);
        let bytes = crate::resources::cache_gc_fs::read_regular_file(
            &directory,
            USES_FILE,
            1024 * 1024,
            deadline,
        )
        .map_err(|error| error.to_string())?;
        match bytes {
            Some(bytes) => {
                use_record_bytes = use_record_bytes
                    .checked_add(bytes.len())
                    .filter(|total| *total <= CACHE_GC_MAX_USE_BYTES)
                    .ok_or_else(|| "cache-use metadata byte limit exceeded".to_string())?;
                let uses: CacheUses = serde_json::from_slice(&bytes).map_err(|error| {
                    format!("cache use record for {} is invalid: {error}", record.env_id)
                })?;
                for entry in uses.entries {
                    use_paths = use_paths
                        .checked_add(1)
                        .filter(|count| *count <= CACHE_GC_MAX_USE_PATHS)
                        .ok_or_else(|| "cache-use path count limit exceeded".to_string())?;
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        return Err("cache-use inspection exceeded its bounded deadline".into());
                    }
                    if !entry.is_absolute() {
                        return Err(format!(
                            "cache use record for {} contains a non-absolute path",
                            record.env_id
                        ));
                    }
                    let resolved = std::fs::canonicalize(&entry);
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        return Err("cache-use inspection exceeded its bounded deadline".into());
                    }
                    match resolved {
                        Ok(path) => {
                            entries.insert(path);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(format!(
                                "cannot resolve cache use {} for {}: {error}",
                                entry.display(),
                                record.env_id
                            ));
                        }
                    }
                }
            }
            None => {
                return Err(format!(
                    "cannot tell which cache entries {} uses",
                    record.env_id
                ));
            }
        }
    }
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("cache-use inspection exceeded its bounded deadline".into());
    }
    Ok(entries)
}

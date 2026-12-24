//! Publishing a finished build into the cache.

use super::{COMPLETE, DEFAULT_CACHE_MAX_BYTES, KEY_FILE, MAX_BYTES_ENV, OUTPUT, io, materialize};
use crate::environments::exec::DriverError;
use std::path::{Component, Path};

/// Store `target` (the build's output) as the complete entry for `key`:
/// staged beside it, then renamed into place.
pub(super) fn publish_build(
    target: &Path,
    entry: &Path,
    key: &str,
    output: &str,
    component: &str,
) -> Result<(), DriverError> {
    if !target.is_dir() {
        return Err(DriverError::Unsupported(format!(
            "{component}: build did not produce {output}"
        )));
    }
    let staging = entry.with_extension("staging");
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(io("clear build staging"))?;
    }
    materialize(target, &staging.join(OUTPUT)).map_err(io("store a build"))?;
    std::fs::write(staging.join(KEY_FILE), key).map_err(io("record a build key"))?;
    std::fs::write(staging.join(COMPLETE), b"").map_err(io("mark a build complete"))?;
    if entry.exists() {
        std::fs::remove_dir_all(entry).map_err(io("replace an incomplete build"))?;
    }
    std::fs::rename(&staging, entry).map_err(io("publish a build"))?;
    Ok(())
}

pub(super) fn single_path_component(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('/')
        && !value.contains('\0')
        && Path::new(value)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

pub(super) fn budget_bytes() -> u64 {
    std::env::var(MAX_BYTES_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_CACHE_MAX_BYTES)
}

/// When a build was last used: its `.complete` marker is rewritten on every hit.
pub(super) fn last_used(entry: &Path) -> Option<i64> {
    std::fs::metadata(entry.join(COMPLETE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
}

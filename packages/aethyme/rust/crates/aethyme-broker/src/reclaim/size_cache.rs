//! Remembered sizes.

use super::*;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SizeCache {
    pub(super) schema_version: u8,
    pub(super) root: PathBuf,
    pub(super) entries: Vec<SizeCacheEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SizeCacheEntry {
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    pub(super) measured_at_ms: i64,
}

fn size_cache_entries(root: &Path, now_ms: i64, window_ms: i64) -> Vec<SizeCacheEntry> {
    let path = root.join(RECLAIM_SIZE_CACHE_FILENAME);
    if ensure_regular_snapshot(&path).is_err() {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(cache) = serde_json::from_slice::<SizeCache>(&bytes) else {
        return Vec::new();
    };
    if cache.schema_version != RECLAIM_SIZE_CACHE_SCHEMA_VERSION || cache.root != root {
        return Vec::new();
    }
    cache
        .entries
        .into_iter()
        .filter(|entry| {
            entry.measured_at_ms <= now_ms
                && now_ms - entry.measured_at_ms <= window_ms
                && is_within(root, &entry.path)
        })
        .collect()
}

/// Sizes another whole-root plan of this root measured within `window_ms`.
/// Anything unreadable, foreign or old is simply not reused.
pub fn recent_sizes(root: &Path, now_ms: i64, window_ms: i64) -> BTreeMap<PathBuf, u64> {
    size_cache_entries(root, now_ms, window_ms)
        .into_iter()
        .map(|entry| (entry.path, entry.bytes))
        .collect()
}

/// Share fresh measurements with the next whole-root plan of this root.
/// They are stamped with `measured_at_ms` (never later than `now_ms`), the
/// time of the oldest of them, and entries already inside the window keep
/// their original time, so a reused size never looks younger than it is.
pub fn record_sizes_at(
    root: &Path,
    now_ms: i64,
    window_ms: i64,
    measured_at_ms: i64,
    measured: &[(PathBuf, u64)],
) -> io::Result<()> {
    let measured_at_ms = measured_at_ms.min(now_ms);
    if measured.is_empty() {
        return Ok(());
    }
    let path = root.join(RECLAIM_SIZE_CACHE_FILENAME);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => ensure_regular_snapshot(&path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut entries = BTreeMap::new();
    for entry in size_cache_entries(root, now_ms, window_ms) {
        entries.insert(entry.path.clone(), entry);
    }
    for (candidate, bytes) in measured {
        entries.insert(
            candidate.clone(),
            SizeCacheEntry {
                path: candidate.clone(),
                bytes: *bytes,
                measured_at_ms,
            },
        );
    }
    let cache = SizeCache {
        schema_version: RECLAIM_SIZE_CACHE_SCHEMA_VERSION,
        root: root.to_path_buf(),
        entries: entries.into_values().collect(),
    };
    let bytes = serde_json::to_vec(&cache).map_err(io::Error::other)?;
    write_bookkeeping(&path, &bytes, |temporary| std::fs::rename(temporary, &path))
}

/// Write a file of the reclaim plan's own in the worktree root through a
/// synced temporary named like the rest of its bookkeeping
/// (`.aethyme-reclaim-plan-tmp-XXXXXX.json`). A temporary that a killed
/// process leaves behind then still reads as broker bookkeeping, so it never
/// stops an otherwise empty root from reading as empty.
pub(super) fn write_bookkeeping<T>(
    target: &Path,
    bytes: &[u8],
    publish: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    crate::atomic_file::with_synced_temporary_named(
        target,
        RECLAIM_TEMPORARY_PREFIX,
        RECLAIM_PLAN_FILENAME_SUFFIX,
        bytes,
        publish,
    )
}

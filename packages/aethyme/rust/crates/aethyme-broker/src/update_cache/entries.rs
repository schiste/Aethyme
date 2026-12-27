//! Reading and writing cache entries.

use super::*;

pub fn age_seconds(fetched_at_unix_ms: i64, now_unix_ms: i64) -> i64 {
    (now_unix_ms - fetched_at_unix_ms) / 1000
}

/// The file an entry for `url` lives in.
///
/// The URL is hashed rather than escaped: it already encodes the channel and
/// any `AETHYME_RELEASE_BASE_URL` override, so one hash per distinct question
/// is exactly the granularity wanted, and no URL can escape the directory.
pub fn cache_path(url: &str) -> Option<PathBuf> {
    let digest = Sha256::digest(url.as_bytes());
    Some(
        default_host_cache_dir()?
            .join(CACHE_SUBDIRECTORY)
            .join(format!("{digest:x}.json")),
    )
}

pub(super) fn read_entry(url: &str) -> Option<CachedManifest> {
    let path = cache_path(url)?;
    let raw = std::fs::read_to_string(&path).ok()?;
    let entry: CachedManifest = serde_json::from_str(&raw).ok()?;
    // A schema bump or a hash collision both mean "not the entry I wanted".
    // Both are handled by ignoring it, which degrades to a live fetch.
    (entry.schema_version == CACHE_SCHEMA_VERSION && entry.url == url).then_some(entry)
}

/// Best-effort write. A cache that cannot be written is a slower `update
/// check`, never a failed one, so every error here is dropped on purpose.
pub(super) fn write_entry(url: &str, bytes: &[u8], now_unix_ms: i64) {
    let Ok(body) = std::str::from_utf8(bytes) else {
        return;
    };
    let Some(path) = cache_path(url) else {
        return;
    };
    let Some(directory) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    let _ = protect_host_state_path(directory, true);

    let entry = CachedManifest {
        schema_version: CACHE_SCHEMA_VERSION,
        url: url.to_string(),
        fetched_at_unix_ms: now_unix_ms,
        body: body.to_string(),
    };
    let Ok(encoded) = serde_json::to_vec_pretty(&entry) else {
        return;
    };
    let Ok(temporary) = tempfile::NamedTempFile::new_in(directory) else {
        return;
    };
    if std::fs::write(temporary.path(), &encoded).is_err() {
        return;
    }
    if temporary.persist(&path).is_ok() {
        let _ = protect_host_state_path(&path, false);
    }
}

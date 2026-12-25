//! Serving a manifest from the cache or the network.

use super::*;

/// Fetch `url`, serving a fresh cached copy instead when one exists.
///
/// `fetch` is injected so the policy above is testable without a network.
pub fn fetch_manifest_cached(
    url: &str,
    now_unix_ms: i64,
    refresh: bool,
    fetch: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Result<ManifestFetch, String> {
    let ttl = ttl_seconds();
    // Disabling the cache disables the stale fallback with it: a zero TTL is a
    // request for live answers only, not for old ones on a bad day.
    let cached = (ttl > 0).then(|| read_entry(url)).flatten();

    if !refresh
        && let Some(entry) = &cached
        && is_fresh(entry.fetched_at_unix_ms, now_unix_ms, ttl)
    {
        return Ok(ManifestFetch {
            bytes: entry.body.clone().into_bytes(),
            age_seconds: age_seconds(entry.fetched_at_unix_ms, now_unix_ms),
            source: ManifestSource::Cache,
        });
    }

    match fetch(url) {
        Ok(bytes) => {
            if ttl > 0 {
                write_entry(url, &bytes, now_unix_ms);
            }
            Ok(ManifestFetch {
                bytes,
                age_seconds: 0,
                source: ManifestSource::Network,
            })
        }
        // Expired is not worthless. An answer from this morning is a better
        // basis for "are you current?" than refusing to answer at all, as long
        // as its age travels with it.
        Err(error) => match cached {
            Some(entry) => Ok(ManifestFetch {
                bytes: entry.body.clone().into_bytes(),
                age_seconds: age_seconds(entry.fetched_at_unix_ms, now_unix_ms).max(0),
                source: ManifestSource::StaleCacheAfterFailure(error),
            }),
            None => Err(error),
        },
    }
}

/// The cached manifest for `url` if one is present and unexpired.
///
/// The read-only half, for callers that must never touch the network:
/// returns `None` rather than fetching, so a cold cache costs nothing.
pub fn read_fresh(url: &str, now_unix_ms: i64) -> Option<ManifestFetch> {
    let ttl = ttl_seconds();
    if ttl == 0 {
        return None;
    }
    let entry = read_entry(url)?;
    if !is_fresh(entry.fetched_at_unix_ms, now_unix_ms, ttl) {
        return None;
    }
    Some(ManifestFetch {
        bytes: entry.body.clone().into_bytes(),
        age_seconds: age_seconds(entry.fetched_at_unix_ms, now_unix_ms),
        source: ManifestSource::Cache,
    })
}

/// True when nothing usable is cached for `url`, so a caller that only reads
/// knows it will keep getting nothing until someone refreshes.
pub fn needs_refresh(url: &str, now_unix_ms: i64) -> bool {
    ttl_seconds() > 0 && read_fresh(url, now_unix_ms).is_none()
}

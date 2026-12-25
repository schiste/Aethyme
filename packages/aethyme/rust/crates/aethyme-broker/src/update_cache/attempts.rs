//! Recording that a refresh is being attempted.

use super::*;

/// Record that a refresh for `url` is being attempted, returning whether this
/// caller is the one that should attempt it.
///
/// A failed fetch writes no entry, so without this an offline machine would
/// launch a fresh attempt at every single session start and never stop. The
/// marker expires on the same clock as the entry it is standing in for, so a
/// machine that comes back online retries on the next ordinary boundary.
///
/// Best effort in both directions: if the marker cannot be written, the answer
/// is "go ahead", because failing to throttle is better than never refreshing.
pub fn claim_refresh_attempt(url: &str, now_unix_ms: i64) -> bool {
    let Some(path) = attempt_path(url) else {
        return true;
    };
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(last) = raw.trim().parse::<i64>()
        && is_fresh(last, now_unix_ms, ttl_seconds())
    {
        return false;
    }
    if let Some(directory) = path.parent() {
        let _ = std::fs::create_dir_all(directory);
        let _ = protect_host_state_path(directory, true);
    }
    // A throttle marker that cannot be written only means the next call
    // checks again; the check itself must not fail over it.
    let _ = std::fs::write(&path, now_unix_ms.to_string());
    true
}

fn attempt_path(url: &str) -> Option<PathBuf> {
    let digest = Sha256::digest(url.as_bytes());
    Some(
        default_host_cache_dir()?
            .join(CACHE_SUBDIRECTORY)
            .join(format!("{digest:x}.attempt")),
    )
}

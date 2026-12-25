//! How old a cached manifest is and whether it is still fresh.

use super::*;

impl ManifestFetch {
    /// A one-line note when the bytes are not live, or `None` when they are.
    ///
    /// Returned rather than printed: the JSON renderers must not grow prose,
    /// and the hook needs the same sentence in a different envelope.
    pub fn freshness_note(&self) -> Option<String> {
        match &self.source {
            ManifestSource::Network => None,
            ManifestSource::Cache => Some(format!(
                "cached release manifest, {}",
                describe_age(self.age_seconds)
            )),
            ManifestSource::StaleCacheAfterFailure(error) => Some(format!(
                "offline: kept the expired cached manifest ({}) because the fetch failed: {error}",
                describe_age(self.age_seconds)
            )),
        }
    }
}

/// Render an age the way a person reads one.
pub fn describe_age(age_seconds: i64) -> String {
    match age_seconds {
        age if age < 90 => "just now".to_string(),
        age if age < 90 * 60 => format!("{}m old", age / 60),
        age if age < 48 * 60 * 60 => format!("{}h old", age / 3600),
        age => format!("{}d old", age / (24 * 3600)),
    }
}

/// The configured lifetime, where zero disables caching entirely.
///
/// An unparseable value falls back to the default rather than failing: a typo
/// in an environment variable must not break `update check`.
pub fn ttl_seconds() -> i64 {
    match std::env::var(TTL_ENVIRONMENT_VARIABLE) {
        Ok(raw) => raw
            .trim()
            .parse::<i64>()
            .unwrap_or(DEFAULT_TTL_SECONDS)
            .max(0),
        Err(_) => DEFAULT_TTL_SECONDS,
    }
}

/// Whether an entry fetched at `fetched_at_unix_ms` is still within `ttl_seconds`.
///
/// A timestamp in the future means the clock moved backwards since the write.
/// That counts as expired: refetching is the recoverable direction, trusting it
/// would pin the entry until the clock caught up.
pub fn is_fresh(fetched_at_unix_ms: i64, now_unix_ms: i64, ttl_seconds: i64) -> bool {
    let age = age_seconds(fetched_at_unix_ms, now_unix_ms);
    age >= 0 && age < ttl_seconds
}

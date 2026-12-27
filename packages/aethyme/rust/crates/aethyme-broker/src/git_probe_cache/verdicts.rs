//! Looking up, recording and forgetting verdicts.

use super::*;

/// The unexpired verdict `location` holds for exactly `key`, if any.
pub(crate) fn lookup(location: &CacheLocation, key: &ProgramKey, now: SystemTime) -> Lookup {
    let CacheLocation::File(path) = location else {
        return Lookup::Miss(MissReason::Disabled);
    };
    let file = match read_cache(path) {
        Ok(Some(file)) => file,
        Ok(None) => return Lookup::Miss(MissReason::Absent),
        Err(()) => return Lookup::Miss(MissReason::Invalid),
    };
    let now_ms = unix_ms(now);
    let mut same_candidate = false;
    for entry in &file.entries {
        if entry.key.candidate != key.candidate {
            continue;
        }
        same_candidate = true;
        if entry.key != *key {
            continue;
        }
        let skew = u64::try_from(FUTURE_SKEW.as_millis()).unwrap_or(u64::MAX);
        if entry.recorded_at_ms > now_ms.saturating_add(skew) {
            return Lookup::Miss(MissReason::Invalid);
        }
        let ttl = u64::try_from(CACHE_TTL.as_millis()).unwrap_or(u64::MAX);
        if now_ms.saturating_sub(entry.recorded_at_ms) >= ttl {
            return Lookup::Miss(MissReason::Expired);
        }
        return Lookup::Hit(entry.verdict.clone());
    }
    Lookup::Miss(if same_candidate {
        MissReason::KeyMismatch
    } else {
        MissReason::Absent
    })
}

/// Record the probe's verdict on exactly `key`, replacing any earlier entry for
/// the same candidate under the same keyed environment. Best effort: a cache
/// that cannot be written only costs the next process a probe.
pub(crate) fn record(
    location: &CacheLocation,
    key: &ProgramKey,
    verdict: CachedVerdict,
    now: SystemTime,
) {
    let CacheLocation::File(path) = location else {
        return;
    };
    let mut entries = match read_cache(path) {
        Ok(Some(file)) => file.entries,
        Ok(None) | Err(()) => Vec::new(),
    };
    entries.retain(|entry| {
        entry.key.candidate != key.candidate || entry.key.selectors != key.selectors
    });
    entries.push(CacheEntry {
        key: key.clone(),
        verdict,
        recorded_at_ms: unix_ms(now),
    });
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.recorded_at_ms));
    entries.truncate(MAX_ENTRIES);
    note_write(write_cache(path, entries));
}

/// Drop every verdict recorded for `candidate`. Called when a probe of it could
/// not run, so nothing older speaks for it. Writes only when there was
/// something to drop.
pub(crate) fn forget(location: &CacheLocation, candidate: &Path) {
    let CacheLocation::File(path) = location else {
        return;
    };
    let Ok(Some(file)) = read_cache(path) else {
        return;
    };
    let candidate = candidate.to_string_lossy();
    let before = file.entries.len();
    let entries: Vec<CacheEntry> = file
        .entries
        .into_iter()
        .filter(|entry| entry.key.candidate != candidate)
        .collect();
    if entries.len() != before {
        note_write(write_cache(path, entries));
    }
}

/// Writes are best effort -- a cache that cannot be written only costs the
/// next process a probe -- but a failure is counted, not dropped.
fn note_write(result: std::io::Result<()>) {
    if result.is_err() {
        crate::phase_telemetry::add("git_probe_cache_write_failed", Duration::ZERO);
    }
}

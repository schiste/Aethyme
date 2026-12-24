//! Writing and forgetting a trust record.

use super::*;

pub(super) fn write_record(path: &Path, record: &TrustRecord) -> Result<(), BrokerOpError> {
    let parent = path.parent().expect("record path has a parent");
    std::fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
    let _ = crate::host_state::protect_host_state_path(parent, true);
    let bytes = serde_json::to_vec_pretty(record).expect("trust record serializes");
    crate::atomic_file::with_synced_temporary(path, &bytes, |temporary| {
        std::fs::rename(temporary, path)
    })
    .map_err(|source| io_error(path, source))
}

/// Record `digests` as trusted. Returns the record path.
pub(crate) fn record_trust(
    main_root: &Path,
    digests: &[&str],
    source: &str,
) -> Result<PathBuf, BrokerOpError> {
    let path = record_path(main_root)?;
    record_trust_at_path(main_root, &path, digests, source)
}

/// Record digests under an explicitly selected host-state root.
#[cfg(test)]
pub(crate) fn record_trust_for_host_state(
    main_root: &Path,
    host_state_dir: &Path,
    digests: &[&str],
    source: &str,
) -> Result<PathBuf, BrokerOpError> {
    let path = record_path_for_host_state(main_root, host_state_dir)?;
    record_trust_at_path(main_root, &path, digests, source)
}

pub(crate) fn record_trust_at_path(
    main_root: &Path,
    path: &Path,
    digests: &[&str],
    source: &str,
) -> Result<PathBuf, BrokerOpError> {
    let mut record = read_record(path)?.unwrap_or_default();
    record.schema_version = RECORD_SCHEMA_VERSION;
    record.repository = main_root.to_string_lossy().into_owned();
    let now = now_ms();
    for digest in digests {
        record
            .trusted
            .retain(|entry| entry.policy_sha256 != *digest);
        record.trusted.push(TrustedPolicy {
            policy_sha256: (*digest).to_string(),
            trusted_at_ms: now,
            source: source.to_string(),
        });
    }
    let excess = record.trusted.len().saturating_sub(MAX_TRUSTED_POLICIES);
    record.trusted.drain(..excess);
    write_record(path, &record)?;
    Ok(path.to_path_buf())
}

/// Remove a repository's trust record. For disposable repositories that
/// trusted their own fixture policy.
#[cfg(test)]
pub(crate) fn forget_record(path: &Path) {
    let _ = std::fs::remove_file(path);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

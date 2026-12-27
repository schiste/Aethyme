use super::*;

/// Lock file serializing trust updates, so concurrent runs lose nothing.
pub const TRUST_LOCK: &str = "trusted-repositories.lock";

/// Trust `sha256` of `path` for `identity`, recording how it was approved.
pub fn record(
    directory: &Path,
    identity: &str,
    sha256: &str,
    path: &Path,
    approval: &str,
) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let lock = crate::service::transport::private_coordination_file(&directory.join(TRUST_LOCK))?;
    let _held = crate::file_lock::ExclusiveFileLock::acquire(lock)?;
    let mut file = read(directory);
    let records = file.repositories.entry(identity.to_string()).or_default();
    records.retain(|record| record.sha256 != sha256);
    records.push(TrustRecord {
        sha256: sha256.to_string(),
        path: path.to_path_buf(),
        trusted_at_ms: super::super::telemetry::now_ms(),
        approval: approval.to_string(),
    });
    let excess = records.len().saturating_sub(KEEP_PER_REPOSITORY);
    records.drain(..excess);
    let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary
        .persist(directory.join(TRUST_FILE))
        .map_err(|error| error.error)?;
    Ok(())
}

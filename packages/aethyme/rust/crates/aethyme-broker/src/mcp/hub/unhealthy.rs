use super::*;

pub(super) fn read_unhealthy(directory: &Path) -> BTreeMap<String, UnhealthyMark> {
    fs::read(directory.join(UNHEALTHY_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// How long clients are turned away for `reason`.
pub(crate) fn unhealthy_for(reason: &str) -> Duration {
    match reason {
        "initialize_timeout" => SLOW_START_FOR,
        _ => UNHEALTHY_FOR,
    }
}

/// Time left on a mark, never more than [`UNHEALTHY_FOR`] (a clock that went
/// backwards must not extend it).
pub(crate) fn unhealthy_left(until_ms: u64, now_ms: u64) -> Option<Duration> {
    (until_ms > now_ms).then(|| Duration::from_millis(until_ms - now_ms).min(UNHEALTHY_FOR))
}

pub(super) fn persist_unhealthy(
    directory: &Path,
    key: &str,
    until_ms: u64,
    reason: &str,
) -> io::Result<()> {
    let lock_file = transport::private_coordination_file(&directory.join(UNHEALTHY_LOCK))?;
    let _held = ExclusiveFileLock::acquire(lock_file)?;
    let now = telemetry::now_ms();
    let mut marks = read_unhealthy(directory);
    marks.retain(|_, mark| mark.until_ms > now);
    marks.insert(
        key.to_string(),
        UnhealthyMark {
            until_ms,
            reason: reason.to_string(),
        },
    );
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&serde_json::to_vec(&marks).map_err(io::Error::other)?)?;
    temporary
        .persist(directory.join(UNHEALTHY_FILE))
        .map_err(|error| error.error)?;
    Ok(())
}

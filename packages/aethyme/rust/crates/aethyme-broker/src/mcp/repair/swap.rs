use super::*;

/// Wait 20 to 80 ms (jittered) before attempt `attempt`, so a retry does not
/// land in step with the application that rewrote the file.
pub(in super::super) fn backoff(attempt: usize) {
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::from(elapsed.subsec_nanos()) % 60)
        .unwrap_or(0);
    std::thread::sleep(Duration::from_millis(
        20 * u64::try_from(attempt - 1).unwrap_or(1) + jitter,
    ));
}

/// Write `bytes` beside `real` and rename it over `real` when the file is
/// still as `before` describes. `Ok(false)`: it changed; nothing written.
pub(in super::super) fn swap(
    real: &Path,
    bytes: &[u8],
    mode: u32,
    before: &Fingerprint,
    hook: &mut dyn FnMut(),
) -> std::io::Result<bool> {
    let directory = real
        .parent()
        .ok_or_else(|| std::io::Error::other("the configuration has no parent directory"))?;
    // Created 0600; removed when dropped on every path that does not persist.
    let mut temporary = tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .tempfile_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(mode))?;
    hook();
    let unchanged = match fingerprint(real) {
        Ok((_, now, _)) => now == *before,
        Err(_) => false,
    };
    if !unchanged {
        // Dropping the temporary file removes it.
        return Ok(false);
    }
    temporary.persist(real).map_err(|error| error.error)?;
    Ok(true)
}

//! Bounded, deadline-checked file reads and digests.

use super::*;

pub(in super::super) fn open_regular_file_nonblocking(
    path: &Path,
) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path did not open as a regular file",
        ));
    }
    Ok(file)
}

pub(in super::super) const GC_FILE_READ_CHUNK_BYTES: usize = 64 * 1024;

pub(in super::super) const GC_METRICS_HEALTH_READ_LIMIT_BYTES: usize = 64 * 1024 * 1024;

pub(in super::super) fn sha256_reader_until_with_clock<R, C>(
    reader: &mut R,
    deadline: Option<Instant>,
    mut now: C,
) -> std::io::Result<Option<(String, u64)>>
where
    R: Read,
    C: FnMut() -> Instant,
{
    let mut digest = Sha256::new();
    let mut bytes_read = 0_u64;
    let mut buffer = [0_u8; GC_FILE_READ_CHUNK_BYTES];
    loop {
        if deadline.is_some_and(|deadline| now() >= deadline) {
            return Ok(None);
        }
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            if deadline.is_some_and(|deadline| now() >= deadline) {
                return Ok(None);
            }
            return Ok(Some((format!("{:x}", digest.finalize()), bytes_read)));
        }
        digest.update(&buffer[..count]);
        bytes_read = bytes_read.saturating_add(count as u64);
    }
}

pub(in super::super) fn sha256_file_until(
    path: &Path,
    deadline: Option<Instant>,
) -> std::io::Result<Option<(String, u64)>> {
    if deadline_expired(deadline) {
        return Ok(None);
    }
    let mut file = open_regular_file_nonblocking(path)?;
    let opened = file.metadata()?;
    let before_path = std::fs::symlink_metadata(path)?;
    if !same_regular_file_version(&opened, &before_path) || deadline_expired(deadline) {
        return Ok(None);
    }
    let Some((digest, bytes)) = sha256_reader_until_with_clock(&mut file, deadline, Instant::now)?
    else {
        return Ok(None);
    };
    let after_open = file.metadata()?;
    let after_path = std::fs::symlink_metadata(path)?;
    if deadline_expired(deadline)
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
        || bytes != opened.len()
    {
        return Ok(None);
    }
    Ok(Some((digest, bytes)))
}

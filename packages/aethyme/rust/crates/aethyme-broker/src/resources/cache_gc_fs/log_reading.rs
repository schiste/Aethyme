//! Reading the tail of the prune log.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn cache_io_error(error: CacheGcFsError) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn read_log_tail(file: &mut File, lines: usize) -> io::Result<Vec<String>> {
    if lines == 0 {
        return Ok(Vec::new());
    }
    let length = file.metadata()?.len();
    let start = length.saturating_sub(CACHE_PRUNE_TAIL_WINDOW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    (&mut *file)
        .take(CACHE_PRUNE_TAIL_WINDOW_BYTES)
        .read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut all: Vec<&str> = text.lines().collect();
    if start > 0 && !all.is_empty() {
        all.remove(0);
    }
    let skip = all.len().saturating_sub(lines);
    Ok(all[skip..].iter().map(|line| (*line).to_string()).collect())
}

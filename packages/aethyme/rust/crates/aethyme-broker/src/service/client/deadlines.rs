//! Time left before a request deadline.

use super::*;

pub(crate) fn deadline_remaining(deadline_ms: i64) -> io::Result<Duration> {
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis(),
    )
    .map_err(io::Error::other)?;
    deadline_remaining_at(now, deadline_ms)
}

pub(super) fn deadline_remaining_at(now: i64, deadline_ms: i64) -> io::Result<Duration> {
    let remaining = deadline_ms
        .checked_sub(now)
        .filter(|ms| *ms > 0 && *ms <= 30 * 60 * 1000)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "shared planning requires a future deadline within 30 minutes",
            )
        })?;
    Ok(Duration::from_millis(remaining as u64))
}

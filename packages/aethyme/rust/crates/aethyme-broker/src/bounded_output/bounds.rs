//! Deadlines and stream limits.

use super::*;

pub(super) fn checked_deadline(budget: Duration) -> io::Result<Instant> {
    Instant::now()
        .checked_add(budget)
        .ok_or_else(|| io::Error::other("process deadline overflow"))
}

pub(super) fn checked_stream_limit(max_stream_bytes: usize) -> io::Result<()> {
    max_stream_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process output limit overflow"))?;
    Ok(())
}

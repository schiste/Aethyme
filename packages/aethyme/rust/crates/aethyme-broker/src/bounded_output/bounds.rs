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

pub(super) fn sleep_until_poll(deadline: Instant) {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if !remaining.is_zero() {
        std::thread::sleep(remaining.min(Duration::from_millis(2)));
    }
}

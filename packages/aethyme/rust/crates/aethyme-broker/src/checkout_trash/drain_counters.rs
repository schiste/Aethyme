//! Priority, drain time and free space.

use super::*;

/// Record that this process raised its disk I/O priority out of the
/// worker's throttle.
pub(crate) fn mark_priority_raised() {
    PRIORITY_RAISED.store(true, Ordering::Relaxed);
}

/// Wall time this process has spent draining the trash.
pub(crate) fn drain_time_this_process() -> Duration {
    Duration::from_nanos(DRAIN_NANOS_THIS_PROCESS.load(Ordering::Relaxed))
}

/// Bytes available to this user on the volume holding `fd`, or `None`
/// when they cannot be read. The deleter measures what an entry freed as
/// the change across its removal: with no per-file `stat` it cannot sum
/// file lengths, and the volume's own figure is what matters. Other writers
/// on the volume make it approximate; it never goes below zero.
pub(super) fn volume_available_bytes(fd: RawFd) -> Option<u64> {
    // SAFETY: `statvfs` is a plain C struct whose zeroed representation is
    // valid; `fstatvfs` fills it before any field is read.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a live descriptor and `stat` is writable for the call.
    if unsafe { libc::fstatvfs(fd, &mut stat) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    let (available, fragment) = (u64::from(stat.f_bavail), stat.f_frsize as u64);
    Some(available.saturating_mul(fragment))
}

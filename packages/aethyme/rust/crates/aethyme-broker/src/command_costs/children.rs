//! What finished child processes used.

/// The processor time of every child this process has waited for.
#[cfg(unix)]
pub(super) fn children_cpu_ms() -> u64 {
    // SAFETY: `rusage` is plain old data, so all-zero is a valid value.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is a live, writable `rusage`.
    if unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &raw mut usage) } != 0 {
        return 0;
    }
    [usage.ru_utime, usage.ru_stime]
        .iter()
        .map(|time| time.tv_sec as u64 * 1_000 + time.tv_usec as u64 / 1_000)
        .sum()
}

#[cfg(not(unix))]
pub(super) fn children_cpu_ms() -> u64 {
    0
}

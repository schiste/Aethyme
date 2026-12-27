//! Comparing and reading process start times.

use super::*;

/// Whether two start readings provably name different processes: more than
/// [`START_MATCH_TOLERANCE_MS`] apart, and not exactly one daylight-saving
/// shift apart.
pub(crate) fn starts_differ(listed_ms: i64, recorded_ms: i64) -> bool {
    let difference = listed_ms.saturating_sub(recorded_ms).saturating_abs();
    difference > START_MATCH_TOLERANCE_MS && difference != DST_SHIFT_MS
}

/// This process's start in epoch milliseconds (whole seconds, the value
/// [`ProcessTable::start_epoch_ms`] reads for it), read for this process
/// alone and with no text in between: `KERN_PROC_PID` on macOS,
/// `/proc/self/stat` and the boot time on Linux. `None` elsewhere or when
/// the read fails; the caller falls back to a process-table snapshot.
pub(crate) fn own_start_epoch_ms() -> Option<i64> {
    #[cfg(target_os = "macos")]
    let seconds = native_process_table::own_start_seconds();
    #[cfg(target_os = "linux")]
    let seconds = linux_own_start_seconds();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let seconds: Option<i64> = None;
    seconds?.checked_mul(1_000)
}

/// This process's start in epoch seconds the way procps computes `lstart`:
/// the boot time (`btime` in `/proc/stat`) plus the start in clock ticks
/// (field 22 of `/proc/self/stat`) divided by the tick rate, truncated.
#[cfg(target_os = "linux")]
// `c_long` is already `i64` on 64-bit targets only.
#[allow(clippy::useless_conversion)]
fn linux_own_start_seconds() -> Option<i64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let boot = std::fs::read_to_string("/proc/stat").ok()?;
    // SAFETY: `sysconf` has no preconditions.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    linux_start_seconds(&stat, &boot, i64::from(ticks))
}

/// [`linux_own_start_seconds`] over given `/proc/self/stat` and `/proc/stat`
/// texts and tick rate. The command name (field 2) may hold spaces and
/// parentheses, so fields are counted after its last `)`.
#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_start_seconds(stat: &str, boot: &str, ticks: i64) -> Option<i64> {
    if ticks <= 0 {
        return None;
    }
    let (_, after_name) = stat.rsplit_once(')')?;
    // Field 3 (state) is the first after the name; field 22 is starttime.
    let start_ticks = after_name
        .split_whitespace()
        .nth(22 - 3)?
        .parse::<i64>()
        .ok()?;
    let boot_seconds = boot
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse::<i64>()
        .ok()?;
    let seconds = boot_seconds.checked_add(start_ticks / ticks)?;
    (seconds > 0).then_some(seconds)
}

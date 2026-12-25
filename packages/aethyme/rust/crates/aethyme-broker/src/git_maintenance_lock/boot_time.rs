//! Reading the boot time from the operating system.

use super::*;

#[cfg(target_os = "macos")]
pub(super) fn read_os_boot_time() -> Result<(String, Timestamp), String> {
    let name = b"kern.boottime\0";
    let mut value = std::mem::MaybeUninit::<libc::timeval>::uninit();
    let mut length = std::mem::size_of::<libc::timeval>();
    // SAFETY: the name is NUL-terminated; value and length point to writable
    // storage of the exact timeval size expected by kern.boottime; no new value
    // is supplied to sysctl.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr().cast(),
            value.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || length != std::mem::size_of::<libc::timeval>() {
        return Err(format!(
            "cannot read kern.boottime: {}",
            io::Error::last_os_error()
        ));
    }
    // SAFETY: sysctl succeeded and returned the full timeval buffer.
    let value = unsafe { value.assume_init() };
    let seconds: i64 = value.tv_sec;
    let micros = u32::try_from(value.tv_usec)
        .ok()
        .filter(|micros| *micros < 1_000_000)
        .ok_or_else(|| "kern.boottime microseconds are invalid".to_string())?;
    Ok((
        "macos_kern_boottime".into(),
        Timestamp {
            seconds,
            nanoseconds: micros * 1_000,
        },
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn read_os_boot_time() -> Result<(String, Timestamp), String> {
    let contents = fs::read_to_string("/proc/stat")
        .map_err(|error| format!("cannot read /proc/stat: {error}"))?;
    let values: Vec<_> = contents
        .lines()
        .filter_map(|line| line.strip_prefix("btime "))
        .collect();
    let [value] = values.as_slice() else {
        return Err("Linux /proc/stat must contain exactly one btime value".into());
    };
    let seconds = value
        .parse::<i64>()
        .map_err(|_| "Linux /proc/stat btime is invalid".to_string())?;
    Ok((
        "linux_proc_stat_btime".into(),
        Timestamp {
            seconds,
            nanoseconds: 0,
        },
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn read_os_boot_time() -> Result<(String, Timestamp), String> {
    Err("native boot-time proof is unsupported on this operating system".into())
}

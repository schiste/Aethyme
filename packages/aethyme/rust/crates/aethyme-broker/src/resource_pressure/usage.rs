//! Memory and processor time of one process.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ProcessUsage {
    pub(crate) footprint_bytes: u64,
    /// Its own time plus that of every child it has already waited for.
    pub(crate) cpu_ms: u64,
}

/// What `pid` uses now; `None` once it ended or where it cannot be read.
#[cfg(target_os = "macos")]
pub(crate) fn process_usage(pid: i64) -> Option<ProcessUsage> {
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: `rusage_info_v2` is plain old data, so all-zero is a valid value.
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a live, writable `rusage_info_v2`, the layout the
    // kernel fills for `RUSAGE_INFO_V2`; the call writes nothing else.
    let status = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            std::ptr::from_mut(&mut info).cast::<libc::rusage_info_t>(),
        )
    };
    let ticks = info.ri_user_time
        + info.ri_system_time
        + info.ri_child_user_time
        + info.ri_child_system_time;
    (status == 0).then(|| ProcessUsage {
        footprint_bytes: info.ri_phys_footprint,
        cpu_ms: ticks_to_ms(ticks),
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn process_usage(_pid: i64) -> Option<ProcessUsage> {
    None
}

/// The kernel counts processor time in ticks of the host's clock: 125/3 ns
/// each on Apple silicon, 1 ns on Intel.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // `libc` points to another crate for these.
fn ticks_to_ms(ticks: u64) -> u64 {
    static SCALE: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    let (numer, denom) = *SCALE.get_or_init(|| {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: `info` is a live, writable `mach_timebase_info`.
        let status = unsafe { libc::mach_timebase_info(&raw mut info) };
        if status == 0 && info.denom != 0 {
            (u64::from(info.numer), u64::from(info.denom))
        } else {
            (1, 1)
        }
    });
    u64::try_from(u128::from(ticks) * u128::from(numer) / u128::from(denom) / 1_000_000)
        .unwrap_or(u64::MAX)
}

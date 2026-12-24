//! The physical memory footprint of processes.

use super::*;

/// One process's physical footprint in bytes. `Some(0)` for a process that
/// exited after the table was sampled: it holds nothing now. `None` when the
/// kernel refuses the read, which leaves that tree's total unknown.
#[cfg(target_os = "macos")]
pub(super) fn physical_footprint(pid: i64) -> Option<u64> {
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
    if status == 0 {
        return Some(info.ri_phys_footprint);
    }
    (std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(0)
}

#[cfg(target_os = "macos")]
pub(super) fn physical_footprints(pids: impl Iterator<Item = i64>) -> Option<BTreeMap<i64, u64>> {
    Some(
        pids.filter_map(|pid| Some((pid, physical_footprint(pid)?)))
            .collect(),
    )
}

#[cfg(not(target_os = "macos"))]
pub(super) fn physical_footprints(_pids: impl Iterator<Item = i64>) -> Option<BTreeMap<i64, u64>> {
    None
}

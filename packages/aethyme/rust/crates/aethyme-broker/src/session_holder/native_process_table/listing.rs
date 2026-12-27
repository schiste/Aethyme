//! The `KERN_PROC_ALL` listing and this process's start.

use super::*;

/// The process table from `sysctl(CTL_KERN, KERN_PROC, KERN_PROC_ALL)`,
/// the source `ps` reads: pid, parent and start time for every process,
/// with no same-user check. (`proc_pidinfo(PROC_PIDTBSDINFO)` refuses
/// other users' processes, pid 1 included, with `EPERM`, and
/// `PROC_PIDT_SHORTBSDINFO` carries no start time.)
pub(in super::super) fn snapshot() -> Result<super::super::ProcessTable, Failure> {
    let processes = list_all()?;
    let locale = StartTimeLocale::from_environment();
    let by_pid = processes
        .iter()
        .map(|process| (i64::from(process.kp_proc.p_pid), process))
        .collect::<std::collections::HashMap<_, _>>();
    let pids = by_pid.keys().copied().collect::<Vec<_>>();
    super::super::assemble_native_table(
        &pids,
        i64::from(std::process::id()),
        i64::from(std::os::unix::process::parent_id()),
        |pid| {
            let process = by_pid.get(&pid).ok_or(libc::ESRCH)?;
            let start_seconds =
                u64::try_from(process.kp_proc.p_starttime.tv_sec).map_err(|_| libc::EINVAL)?;
            // A start that cannot be formatted is not a complete row.
            let started = locale.format(start_seconds).ok_or(libc::EINVAL)?;
            let comm = process
                .kp_proc
                .p_comm
                .iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| char::from(*byte))
                .collect::<String>();
            Ok(super::super::NativeProcess {
                ppid: i64::from(process.kp_eproc.e_ppid),
                started,
                comm,
                started_epoch_s: i64::try_from(start_seconds).ok(),
            })
        },
    )
}

/// Every `kinfo_proc`, sized with the two-call pattern and listed again,
/// larger, when the table grew between the calls (`ENOMEM`); see
/// [`super::list_kinfo_with_retries`] for the retry rules.
fn list_all() -> Result<Vec<KinfoProc>, Failure> {
    let element = std::mem::size_of::<KinfoProc>();
    let mut name = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
    let size_query = || {
        let mut name = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
        let mut needed = 0usize;
        // SAFETY: `name` holds three MIB entries; a null buffer asks only
        // for the size, written to `needed`.
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut needed,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            Ok(needed)
        } else {
            Err(errno())
        }
    };
    let fetch = |capacity: usize| {
        // SAFETY: `KinfoProc` is plain old data; zero is a valid value.
        let mut buffer: Vec<KinfoProc> = vec![unsafe { std::mem::zeroed() }; capacity];
        let mut size = capacity * element;
        // SAFETY: `buffer` owns `size` writable bytes of `KinfoProc`
        // storage; the kernel updates `size` to the bytes written.
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            Ok((buffer, size))
        } else {
            Err(errno())
        }
    };
    super::super::list_kinfo_with_retries(element, size_query, fetch)
}

/// This process's start in epoch seconds, from
/// `sysctl(CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid())`: one entry,
/// this process only, so it needs no right to list other processes
/// (the `KERN_PROC_ALL` listing and `ps` a sandbox refuses).
pub(in super::super) fn own_start_seconds() -> Option<i64> {
    let pid = libc::c_int::try_from(std::process::id()).ok()?;
    let mut name = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    // SAFETY: `KinfoProc` is plain old data; zero is a valid value.
    let mut entry: KinfoProc = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<KinfoProc>();
    // SAFETY: `name` holds four MIB entries and `entry` owns `size`
    // writable bytes; the kernel updates `size` to the bytes written.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            4,
            (&mut entry as *mut KinfoProc).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || size != std::mem::size_of::<KinfoProc>() || entry.kp_proc.p_pid != pid {
        return None;
    }
    // `time_t` is `i64` on LP64 macOS.
    let seconds: i64 = entry.kp_proc.p_starttime.tv_sec;
    (seconds > 0).then_some(seconds)
}

fn errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

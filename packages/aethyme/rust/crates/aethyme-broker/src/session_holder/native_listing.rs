//! Building a table from a native listing.

#[cfg(any(target_os = "macos", all(test, unix)))]
use super::*;

/// A process's command line, read natively for a row a native listing
/// produced; `(name)` when arguments cannot be read. This fallback can differ
/// from `ps`, which may expose an executable path for the same process.
#[cfg(target_os = "macos")]
pub(super) fn native_process_args(pid: i64, comm: &str) -> String {
    native_process_table::args(pid).unwrap_or_else(|| format!("({comm})"))
}

/// Rows parsed from `ps` carry their command line; nothing else creates rows.
#[cfg(not(target_os = "macos"))]
pub(super) fn native_process_args(_pid: i64, _comm: &str) -> String {
    String::new()
}

/// Build a process table from a native listing, refusing to call a partial
/// one complete. A process that exited between the listing and its read
/// (`ESRCH`) is simply absent, as it would be from `ps`. A refused read
/// (`EPERM`/`EACCES`) means this caller cannot see other processes, which
/// would make every live holder look gone: the listing is `Denied`. Any
/// other error fails it. The table must hold the caller, its parent and
/// pid 1, each of which provably exists.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) fn assemble_native_table(
    pids: &[i64],
    caller: i64,
    caller_parent: i64,
    mut read: impl FnMut(i64) -> Result<NativeProcess, i32>,
) -> Result<ProcessTable, NativeListingFailure> {
    let mut rows = HashMap::with_capacity(pids.len());
    for &pid in pids {
        match read(pid) {
            Ok(process) => {
                rows.insert(
                    pid,
                    ProcessRow {
                        ppid: process.ppid,
                        started: process.started,
                        args: std::sync::OnceLock::new(),
                        comm: process.comm,
                        started_epoch_s: process.started_epoch_s,
                    },
                );
            }
            Err(libc::ESRCH) => {}
            Err(libc::EPERM | libc::EACCES) => {
                crate::phase_telemetry::add(
                    "holder_process_table_native_denied_process_read",
                    Duration::ZERO,
                );
                return Err(NativeListingFailure::Denied);
            }
            Err(_) => return Err(NativeListingFailure::Failed),
        }
    }
    for required in [caller, caller_parent, 1] {
        if !rows.contains_key(&required) {
            return Err(NativeListingFailure::Failed);
        }
    }
    Ok(ProcessTable { rows })
}

/// How a `KERN_PROC_ALL` read ended: the number of whole `element`-sized
/// entries, or why the listing is not a complete observation. A refusal of
/// the sysctl itself is `Denied`; any other error, an empty answer or a
/// short (partial-entry) read is `Failed`.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) fn kinfo_listing_outcome(
    read: Result<usize, i32>,
    element: usize,
) -> Result<usize, NativeListingFailure> {
    match read {
        Ok(bytes) if element > 0 && bytes > 0 && bytes % element == 0 => Ok(bytes / element),
        Ok(_) => Err(NativeListingFailure::Failed),
        Err(libc::EPERM | libc::EACCES) => Err(NativeListingFailure::Denied),
        Err(_) => Err(NativeListingFailure::Failed),
    }
}

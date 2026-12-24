//! Identity of gate directories and pid records.

use super::*;

fn same_gate_directory_identity(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_dir() || !right.is_dir() || right.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub(super) fn same_gate_directory_version(
    left: &std::fs::Metadata,
    right: &std::fs::Metadata,
) -> bool {
    if !same_gate_directory_identity(left, right) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub(super) fn parse_checked_gate_pid_record(content: &str) -> Option<GatePidRecord> {
    let fields = content.split_whitespace().take(7).collect::<Vec<_>>();
    if !matches!(fields.len(), 2..=6) {
        return None;
    }
    if let Some(checkout) = fields.get(5)
        && *checkout != "-"
        && decode_gate_checkout(checkout).is_none()
    {
        return None;
    }
    let record = GatePidRecord::parse(content)?;
    if record.pgid <= 1 {
        return None;
    }
    if let Some(pid) = fields.get(2)
        && *pid != "-"
        && pid.parse::<i32>().ok().is_none_or(|pid| pid <= 1)
    {
        return None;
    }
    if let Some(start) = fields.get(3)
        && *start != "-"
        && start.parse::<u64>().is_err()
    {
        return None;
    }
    Some(record)
}

pub(super) fn checked_gate_record_active(record: &GatePidRecord) -> Option<bool> {
    if record.pgid <= 1 || record.pid.is_some_and(|pid| pid <= 1) {
        return None;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal zero observes the strictly positive recorded group
        // without sending a signal or changing any process state.
        let status = unsafe { libc::killpg(record.pgid, 0) };
        if status == 0 {
            return Some(true);
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EPERM) => return Some(true),
            Some(libc::ESRCH) => {}
            _ => return None,
        }
        if let Some(pid) = record.pid {
            if let Some(start) = process_start_time(pid) {
                return Some(record.start.is_none_or(|recorded| recorded == start));
            }
            // A missing start-time observation may reflect an observation
            // failure. Only ESRCH independently proves the leader is absent.
            // SAFETY: signal zero only probes the positive parsed leader PID.
            if unsafe { libc::kill(pid, 0) } == 0 {
                return None;
            }
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => Some(false),
                _ => None,
            };
        }
        Some(false)
    }
    #[cfg(not(unix))]
    {
        let _record = record;
        None
    }
}

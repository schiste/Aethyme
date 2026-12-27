use super::*;

/// Whether the process `pid` that started at `started` still runs: dead
/// when the pid is gone or now belongs to a process with another start time.
pub(super) fn liveness(pid: u32, started: &str) -> Liveness {
    let Ok(target) = libc::pid_t::try_from(pid) else {
        return Liveness::Unknown;
    };
    if target <= 1 || started.is_empty() {
        return Liveness::Unknown;
    }
    // SAFETY: kill with signal 0 sends nothing; it only checks existence.
    let probed = unsafe { libc::kill(target, 0) };
    if probed != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return Liveness::Dead;
    }
    match process_start(pid) {
        Some(current) if current == started => Liveness::Alive,
        Some(_) => Liveness::Dead,
        None => Liveness::Unknown,
    }
}

/// Whether `pid` still leads `process_group`.
pub(super) fn leads_group(pid: u32, process_group: u32) -> bool {
    let Ok(target) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: getpgid takes no pointers; it only reads the process's group.
    let group = unsafe { libc::getpgid(target) };
    pid == process_group && u32::try_from(group).ok() == Some(process_group)
}

/// Stop the process groups that hubs which are now dead recorded, when each
/// group's leader still has the recorded pid and start time. A record whose
/// owner hub runs (any build) or cannot be judged is left alone.
pub fn reap_recorded_upstreams(directory: &Path) -> ReapReport {
    let mut report = ReapReport::default();
    let mut matched: Vec<UpstreamRecord> = Vec::new();
    let Ok(entries) = fs::read_dir(directory.join(RECORDS_DIRECTORY)) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(record) = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<UpstreamRecord>(&bytes).ok())
        else {
            let stale = fs::metadata(&path)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > STALE_RECORD);
            if stale {
                report.stale_removed += 1;
                crate::warn_unrecorded(
                    "forget a stale MCP upstream record",
                    fs::remove_file(&path),
                );
            }
            continue;
        };
        match liveness(record.owner_pid, &record.owner_started) {
            Liveness::Alive => {
                report.owner_alive += 1;
                continue;
            }
            Liveness::Unknown => {
                report.owner_unknown += 1;
                continue;
            }
            Liveness::Dead => {}
        }
        if liveness(record.pid, &record.started) == Liveness::Alive {
            if !leads_group(record.pid, record.process_group) {
                report.group_mismatch += 1;
                crate::warn_unrecorded("forget an MCP upstream record", fs::remove_file(&path));
                continue;
            }
            send_signal(record.process_group, libc::SIGTERM);
            report.stopped.push(record.process_group);
            matched.push(record);
        } else {
            report.leader_gone += 1;
        }
        crate::warn_unrecorded("forget an MCP upstream record", fs::remove_file(&path));
    }
    if !matched.is_empty() {
        let spawned = thread::Builder::new()
            .name("mcp-hub-reap".into())
            .spawn(move || {
                thread::sleep(STOP_GRACE);
                // Only a leader that is still the recorded process.
                for record in matched {
                    if liveness(record.pid, &record.started) == Liveness::Alive
                        && leads_group(record.pid, record.process_group)
                    {
                        send_signal(record.process_group, libc::SIGKILL);
                    }
                }
            });
        crate::warn_unrecorded("schedule an MCP upstream kill", spawned);
    }
    report
}

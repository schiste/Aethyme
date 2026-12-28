//! The large processes agents started.

use super::may_pause::{may_pause, program};
use super::paused_state::Paused;
use crate::session_holder::ProcessTable;

/// Smaller processes are left alone. Low on purpose: many processes that have
/// only just started can fill what is left while the large ones are paused.
pub(super) const MIN_FOOTPRINT_MIB: u64 = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub(super) pid: i32,
    pub(super) start: u64,
    pub(super) program: String,
    pub(super) footprint_mib: u64,
}

/// Every large process under an agent that may be paused and is not. Empty
/// when the process table or the footprints cannot be read.
pub(super) fn large_agent_processes(paused: &[Paused]) -> Vec<Candidate> {
    let Some(table) = ProcessTable::snapshot() else {
        return Vec::new();
    };
    let Some(footprints) = crate::resource_pressure::physical_footprints(table.pids()) else {
        return Vec::new();
    };
    let agents = table.agent_pids();
    footprints
        .into_iter()
        .map(|(pid, bytes)| (pid, bytes / (1024 * 1024)))
        .filter(|(pid, mib)| *mib >= MIN_FOOTPRINT_MIB && !agents.contains(pid))
        .filter_map(|(pid, footprint_mib)| {
            let lineage: Vec<String> = table
                .lineage_to_agent_root(pid)?
                .into_iter()
                .map(|process| process.command)
                .collect();
            let pid = i32::try_from(pid).ok()?;
            let start = crate::gates::process_start_time(pid)?;
            let known = |p: &Paused| p.pid == pid && p.start == start;
            (may_pause(&lineage) && !paused.iter().any(known)).then(|| Candidate {
                pid,
                start,
                program: program(&lineage[0]).to_owned(),
                footprint_mib,
            })
        })
        .collect()
}

/// The memory installed in this host.
#[cfg(unix)]
pub(super) fn host_memory_mib() -> Option<u64> {
    // SAFETY: `sysconf` takes no pointers and only reads configuration.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let bytes = u64::try_from(pages).ok()? * u64::try_from(size).ok()?;
    Some(bytes / (1024 * 1024))
}

#[cfg(not(unix))]
pub(super) fn host_memory_mib() -> Option<u64> {
    None
}

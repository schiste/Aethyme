//! Creating a queue ticket and dropping it.

use super::*;

/// One waiter's place in the lifecycle queue, removed when dropped.
pub(super) struct LifecycleTicket {
    pub(super) directory: PathBuf,
    pub(super) path: PathBuf,
    pub(super) file: File,
    pub(super) key: LifecycleTicketKey,
    pub(super) process_start: u64,
    pub(super) refreshed: Instant,
    /// Whether this waiter has aged; written into the ticket for others.
    pub(super) aged: bool,
    /// Distinct later arrivals this waiter has seen ahead of it.
    pub(super) passed_by: std::collections::HashSet<String>,
    /// Since when no earlier arrival has been ahead of this waiter.
    pub(super) eligible_since_ns: Option<u128>,
}

impl LifecycleTicket {
    pub(super) fn enqueue(main_root: &Path, wait: Duration) -> Option<Self> {
        let directory = lifecycle_waiters_directory(main_root).ok()?;
        let enqueue_ns = host_monotonic_ns();
        let key = LifecycleTicketKey {
            deadline_ns: enqueue_ns.saturating_add(wait.as_nanos()),
            enqueue_ns,
            pid: std::process::id(),
            sequence: LIFECYCLE_TICKET_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        };
        Self::create(directory, key, own_process_start())
    }

    pub(super) fn create(
        directory: PathBuf,
        key: LifecycleTicketKey,
        process_start: u64,
    ) -> Option<Self> {
        let path = directory.join(lifecycle_ticket_file_name(key, process_start));
        let file = Self::open_new(&path)?;
        let ticket = Self {
            directory,
            path,
            file,
            key,
            process_start,
            refreshed: Instant::now(),
            aged: false,
            passed_by: std::collections::HashSet::new(),
            eligible_since_ns: None,
        };
        ticket.write_heartbeat();
        Some(ticket)
    }

    pub(super) fn open_new(path: &Path) -> Option<File> {
        let mut options = OpenOptions::new();
        // `create_new` refuses anything already at the name, a symlink included.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path).ok()
    }
}

impl Drop for LifecycleTicket {
    fn drop(&mut self) {
        // Best effort: a ticket left behind is removed by the next waiter once
        // this process is gone.
        std::fs::remove_file(&self.path).ok();
    }
}

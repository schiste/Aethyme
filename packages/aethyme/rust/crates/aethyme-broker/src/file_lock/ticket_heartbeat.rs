//! Keeping a queue ticket alive.

use super::*;

impl LifecycleTicket {
    pub(super) fn rank(&self) -> LifecycleRank {
        LifecycleRank {
            key: self.key,
            aged: self.aged,
        }
    }

    /// Fixed width, so a rewrite in place never leaves a longer tail behind.
    /// Only the owner writes its ticket; others only read it.
    pub(super) fn write_heartbeat(&self) {
        use std::os::unix::fs::FileExt;
        let contents = format!(
            "heartbeat={:039} aged={} passed={:03} eligible_since={:039}\n",
            host_monotonic_ns(),
            u8::from(self.aged),
            self.passed_by.len().min(999),
            self.eligible_since_ns.unwrap_or(0),
        );
        self.file.write_all_at(contents.as_bytes(), 0).ok();
    }

    /// Count the later arrivals a scan found ahead of this waiter and note
    /// when no earlier arrival was; once it has aged, publish that at once.
    pub(super) fn observe(&mut self, view: &LifecycleQueueView) {
        if self.aged {
            return;
        }
        let now_ns = host_monotonic_ns();
        self.passed_by.extend(view.later_ahead.iter().cloned());
        if view.earlier_ahead == 0 && self.eligible_since_ns.is_none() {
            self.eligible_since_ns = Some(now_ns);
        }
        if lifecycle_ticket_has_aged(self.passed_by.len(), self.eligible_since_ns, now_ns) {
            self.aged = true;
            self.write_heartbeat();
            crate::phase_telemetry::add("lifecycle_lock_ticket_aged", Duration::ZERO);
        }
    }

    /// At most every [`LIFECYCLE_TICKET_HEARTBEAT`]: write a fresh heartbeat so
    /// other waiters can tell a live waiter from a stopped one, and put the
    /// ticket back under its own name if something removed it (a waiter that
    /// misjudged it, or a cleanup), so this waiter keeps its place.
    pub(super) fn heartbeat(&mut self) {
        if self.refreshed.elapsed() < LIFECYCLE_TICKET_HEARTBEAT {
            return;
        }
        self.refreshed = Instant::now();
        match std::fs::symlink_metadata(&self.path) {
            Ok(_) => self.write_heartbeat(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let path = self
                    .directory
                    .join(lifecycle_ticket_file_name(self.key, self.process_start));
                if let Some(file) = Self::open_new(&path) {
                    self.file = file;
                    self.path = path;
                    self.write_heartbeat();
                    crate::phase_telemetry::add("lifecycle_lock_ticket_recreated", Duration::ZERO);
                }
            }
            Err(_) => {}
        }
    }
}

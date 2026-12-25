//! Recording this process's wait.

use super::*;

impl WaitRegistration {
    /// Record that this process has started waiting. Recording is advisory:
    /// a failure to write warns and the wait goes on unrecorded.
    pub(crate) fn start(
        main_root: &Path,
        session_id: Option<i64>,
        kind: &str,
        resource: &str,
        holder: &str,
    ) -> Self {
        let pid = std::process::id();
        let sequence = NEXT_WAIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let registration = Self {
            path: waits_dir(main_root).join(format!("{pid}-{sequence}.json")),
            record: WaitRecord {
                pid: i64::from(pid),
                session_id,
                kind: kind.to_string(),
                resource: resource.to_string(),
                holder: holder.to_string(),
                started_at_ms: epoch_ms(),
            },
        };
        prune_gone(&waits_dir(main_root), crate::broker::pid_alive);
        registration.persist();
        registration
    }

    /// The holder changed or aged; keep the record current.
    pub(crate) fn update_holder(&mut self, holder: &str) {
        if self.record.holder != holder {
            self.record.holder = holder.to_string();
            self.persist();
        }
    }

    fn persist(&self) {
        let Ok(bytes) = serde_json::to_vec(&self.record) else {
            return;
        };
        let target = &self.path;
        let written = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                crate::atomic_file::with_synced_temporary(target, &bytes, |temporary| {
                    std::fs::rename(temporary, target)
                })
            });
        crate::warn_unrecorded("record a lock wait", written);
    }
}

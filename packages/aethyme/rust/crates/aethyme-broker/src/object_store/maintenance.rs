//! The broker's loose-object advice and repack.

use super::*;

impl Broker {
    pub(super) fn loose_object_estimate(&self) -> Option<u64> {
        let _span = crate::phase_telemetry::span("object_store_probe");
        let common_dir = self.repo_handle().git_common_dir().ok()?;
        estimated_loose_objects(&common_dir)
    }

    /// Status advice naming an object store that is slowing object reads.
    pub(crate) fn object_store_advice(&self) -> Option<StatusAdvice> {
        let estimate = self.loose_object_estimate()?;
        if estimate < LOOSE_OBJECT_THRESHOLD {
            return None;
        }
        let root = self.main_root().display().to_string();
        Some(StatusAdvice {
            id: "repository.loose-objects",
            severity: StatusAdviceSeverity::Notice,
            reason: "many loose Git objects slow the object reads behind finish and cleanup",
            summary: format!(
                "about {estimate} loose Git objects (threshold {LOOSE_OBJECT_THRESHOLD}); \
                 `broker finish` starts one non-pruning repack a day, or run it now"
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!("estimated from {root}/.git/objects/17")],
            commands: vec![format!("git -C {} gc --no-prune", shell_quote(&root))],
        })
    }

    /// Start one detached `git gc --no-prune` when the store is over the
    /// threshold and none was started in the last day. Returns the estimate
    /// the repack was started for.
    ///
    /// `--no-prune` deletes no object, so the repack cannot remove something a
    /// concurrent session is about to reference; Git's own `gc.pid` lock makes
    /// a second concurrent repack a no-op. The start is recorded before the
    /// spawn, so a repack that cannot start is not retried by every finish.
    pub(crate) fn maybe_start_object_store_maintenance(
        &mut self,
    ) -> Result<Option<u64>, BrokerOpError> {
        if !maintenance_enabled()
            || crate::gc::background_process_is_suppressed()
            || crate::host_state::path_is_ephemeral(self.main_root())
        {
            return Ok(None);
        }
        let Some(estimate) = self.loose_object_estimate() else {
            return Ok(None);
        };
        let now = now_ms();
        let last_started = self
            .store_ref()
            .meta_get(MAINTENANCE_STARTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok());
        if !maintenance_due(estimate, last_started, now) {
            return Ok(None);
        }
        if self
            .storage_context()
            .host_state_dir
            .as_deref()
            .is_some_and(crate::gc::coordination::enabled)
        {
            // Merely requesting a turn does not start the one-day clock.
            self.store_ref()
                .meta_set(PENDING_REPACK, &now.to_string())?;
            crate::gc::due_check::request_due_check(self.store_ref());
            self.admit_worker_after_open()?;
            crate::gc::coordination::note("repack_queued");
            return Ok(None);
        }
        self.store()
            .meta_set(MAINTENANCE_STARTED_KEY, &now.to_string())?;
        let mut command = crate::git::git_command();
        command
            .args(["gc", "--no-prune", "--quiet"])
            .current_dir(self.main_root())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            // Its own group: the repack must outlive this command and must not
            // be signalled with it.
            command.process_group(0);
        }
        let started = command.spawn().is_ok();
        let payload = serde_json::json!({
            "estimated_loose_objects": estimate,
            "threshold": LOOSE_OBJECT_THRESHOLD,
            "started": started,
        })
        .to_string();
        self.store().append_event(
            crate::events::BROKER_OBJECT_STORE_MAINTENANCE_STARTED,
            None,
            Some(&payload),
        )?;
        Ok(started.then_some(estimate))
    }
}

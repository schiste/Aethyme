//! Process a finish request in a detached checker. The checker holds the
//! host permit through the foreground Git child, never in the agent process.
use super::*;

impl Broker {
    pub(crate) fn run_queued_repack(&mut self) -> Result<(), BrokerOpError> {
        let Some(generation) = self
            .store_ref()
            .meta_get(PENDING_REPACK)?
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        if !maintenance_enabled()
            || crate::gc::background_process_is_suppressed()
            || crate::host_state::path_is_ephemeral(self.main_root())
            || !crate::gc::artifact_worker_runtime_is_aligned()
        {
            return Ok(());
        }
        let crate::gc::HostWorkerSlot::Held(_permit) = crate::gc::try_host_artifact_worker_slot()
        else {
            crate::gc::coordination::note("repack_deferred");
            return Ok(());
        };
        let Some(estimate) = self.loose_object_estimate() else {
            return Ok(());
        };
        let now = now_ms();
        let last = self
            .store_ref()
            .meta_get(MAINTENANCE_STARTED_KEY)?
            .and_then(|v| v.parse().ok());
        if maintenance_due(estimate, last, now) {
            let _scope = crate::phase_telemetry::git_caller("repack");
            let mut command = crate::git::git_command();
            command
                .args(["-c", "gc.autoDetach=false", "gc", "--no-prune", "--quiet"])
                .current_dir(self.main_root())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let _span = crate::phase_telemetry::subprocess_span(&command);
            let Ok(mut child) = crate::bounded_output::spawn_serialized(&mut command) else {
                crate::gc::coordination::note("repack_spawn_failed");
                return Ok(());
            };
            let recorded = self
                .store_ref()
                .meta_set(MAINTENANCE_STARTED_KEY, &now.to_string());
            let payload=serde_json::json!({"estimated_loose_objects":estimate,"threshold":LOOSE_OBJECT_THRESHOLD,"started":true}).to_string();
            let event = self.store().append_event(
                crate::events::BROKER_OBJECT_STORE_MAINTENANCE_STARTED,
                None,
                Some(&payload),
            );
            if !child.wait().is_ok_and(|s| s.success()) {
                crate::gc::coordination::note("repack_failed");
            }
            recorded?;
            event?;
        }
        self.store_ref()
            .meta_compare_and_set(PENDING_REPACK, Some(&generation), "")?;
        Ok(())
    }
}

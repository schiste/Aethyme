//! The last sweep report and pacing summary.

use super::*;

impl Broker {
    pub(crate) fn last_artifact_sweep_report(
        &self,
    ) -> Result<Option<ArtifactSweepLastReport>, BrokerOpError> {
        let namespace = self.storage_context().artifact_sweep_namespace()?;
        let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
        let Some(value) = bounded_text_meta_get(
            self.store_ref(),
            &key,
            ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES,
            "scoped artifact-sweep report",
        )?
        else {
            return Ok(None);
        };
        let mut report: ArtifactSweepLastReport =
            serde_json::from_str(&value).map_err(|error| BrokerOpError::InvalidStorageContext {
                reason: format!("scoped artifact-sweep report is invalid JSON: {error}")
                    .into_boxed_str(),
            })?;
        // Pacing telemetry is advisory: a missing or unreadable summary never
        // hides the sweep report itself.
        let pacing_key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_PACING_SUMMARY_KEY);
        report.unattended_pacing = bounded_text_meta_get(
            self.store_ref(),
            &pacing_key,
            ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES,
            "unattended pacing summary",
        )
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str(&value).ok());
        Ok(Some(report))
    }

    /// Persist the installed pacer's telemetry for this worker run and add it
    /// to the run's phase timings, so the run's `command-metrics.jsonl` row
    /// says where its wall time went: how long it waited for, held and
    /// deleted under the host's deleter slot, and waited for a judging
    /// permit. Foreground commands have no pacer and record nothing.
    pub(in super::super) fn persist_unattended_pacing_summary(&mut self) {
        // Whatever the run still holds goes back before it is counted.
        unattended_pacing::release_host_deleter_slot();
        let Some(summary) = unattended_pacing::current_summary(now_ms()) else {
            return;
        };
        for (phase, millis) in [
            (
                "artifact_worker_host_deleter_wait",
                summary.host_lock_wait_ms,
            ),
            ("artifact_worker_host_slot_held", summary.host_slot_held_ms),
            (
                "artifact_worker_host_slot_deleting",
                summary.host_slot_deleting_ms,
            ),
            (
                "artifact_worker_judge_permit_wait",
                summary.judge_permit_wait_ms,
            ),
            (
                "artifact_worker_pacer_memory_pause",
                summary.memory_pause_ms,
            ),
            ("artifact_worker_pacer_load_wait", summary.load_pause_ms),
            (
                "artifact_worker_pacer_memory_warning_wait",
                summary.memory_warning_pause_ms,
            ),
            (
                "artifact_worker_pacer_limiter_sleep",
                summary.limiter_sleep_ms,
            ),
            (
                "artifact_worker_pacer_scan_limiter_sleep",
                summary.scan_limiter_sleep_ms,
            ),
        ] {
            crate::phase_telemetry::add(phase, Duration::from_millis(millis));
        }
        for (phase, count) in [
            (
                "artifact_worker_pacer_memory_backoffs",
                summary.pressure_yields,
            ),
            (
                "artifact_worker_pacer_load_throttled",
                summary.load_throttled,
            ),
            (
                "artifact_worker_pacer_memory_warning_throttled",
                summary.memory_warning_throttled,
            ),
            ("artifact_worker_host_slot_busy", summary.host_slot_busy),
            (
                "artifact_worker_judge_permit_busy",
                summary.judge_permit_busy,
            ),
        ] {
            for _ in 0..count.min(4096) {
                crate::phase_telemetry::add(phase, Duration::ZERO);
            }
        }
        let encoded = serde_json::json!(&summary).to_string();
        crate::warn_unrecorded(
            "record unattended deletion pacing summary",
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PACING_SUMMARY_KEY, &encoded),
        );
    }

    /// A deferred request found this repository's worker already alive. The
    /// running worker serves it; count it so the run can report coalescing.
    /// True when this repository's detached worker holds its singleton lock,
    /// after counting the request as coalesced into that run (as an open that
    /// found work due and the worker running always did). The probe takes
    /// the lock only for the instant of the check and releases it at once:
    /// an admission that goes on to launch takes it again, as before, so a
    /// probe never holds the lock across the due checks and never hides a
    /// pressure request's launch from another process.
    pub(in super::super) fn worker_admission_coalesced_into_live_worker(
        &mut self,
        root: &Path,
    ) -> Result<bool, BrokerOpError> {
        let _span = crate::phase_telemetry::span("worker_admission_live_worker_probe");
        let alive = try_artifact_sweep_worker_lock(root)?.is_none();
        if !alive {
            crate::phase_telemetry::add("worker_admission_due_checks_run", Duration::ZERO);
            return Ok(false);
        }
        crate::phase_telemetry::add("worker_admission_skipped_live_worker", Duration::ZERO);
        crate::warn_unrecorded(
            "count coalesced artifact worker request",
            self.record_coalesced_artifact_worker_request(),
        );
        Ok(true)
    }

    pub(in super::super) fn record_coalesced_artifact_worker_request(
        &mut self,
    ) -> Result<(), BrokerOpError> {
        let count = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY)?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        self.artifact_sweep_meta_set(
            ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY,
            &count.saturating_add(1).to_string(),
        )
    }
}

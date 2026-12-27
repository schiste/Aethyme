//! Asking for the sweep backlog to continue.

use super::*;

impl Broker {
    /// Run the autonomous artifact sweep now with the full policy budget,
    /// scaled by disk pressure, regardless of cadence. Safety rules are the
    /// ones broker open applies; only the budget and the schedule differ.
    pub fn gc_sweep_artifacts(&mut self) -> Result<ArtifactSweepReport, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        // An explicit sweep (an operator's, or the scheduled service's tick)
        // confirms the checkout trash entries no process table can: their
        // mover's start time was unreadable (a sandboxed command), so the
        // paced deleter would keep them forever. The proofs are those of
        // `gc apply`, which applies them whatever plan it is given: the entry
        // still has its recorded identity, it is over a day old, and no open
        // session uses its path. Nothing is deleted here; the paced host
        // deleter removes confirmed entries with its own checks.
        // A read-only snapshot (`--read-only-snapshot`) writes nothing.
        let reconcile = if self.store_ref().is_read_only() {
            crate::broker::StaleTrashReconcile::default()
        } else {
            let _span = crate::phase_telemetry::span("gc_sweep_confirm_stale_trash");
            self.reconcile_stale_pending_trash_rows()
        };
        // A rebound confirmed row is deletable again: the paced deleter
        // takes it with its usual checks.
        if reconcile.confirmed > 0 || reconcile.rebound > 0 {
            self.request_checkout_retirement_run();
        }
        let (budget_ms, urgency) = self.artifact_sweep_budget(&policy, ArtifactSweepScope::Drain);
        let outcome = self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::Drain)?;
        let artifact_lane = last_artifact_sweep_lane();
        let checkout_trash = CheckoutTrashBacklog {
            confirmed_this_pass: reconcile.confirmed,
            dropped_missing_this_pass: reconcile.dropped_missing,
            kept_too_young: reconcile.too_young,
            kept_identity_changed: reconcile.identity_changed,
            kept_session_in_use: reconcile.session_in_use,
            kept_trash_unavailable: reconcile.trash_unavailable,
            confirmed_dropped_missing_this_pass: reconcile.confirmed_dropped_missing,
            rebound_this_pass: reconcile.rebound,
            rebind_refused_this_pass: reconcile.rebind_refused,
            rebind_proven_old_devices_mixed_this_pass: reconcile.rebind_proven_old_devices_mixed,
            ..self.checkout_trash_backlog_summary()
        };
        crate::phase_telemetry::attach(
            "gc_sweep_pass",
            serde_json::json!({
                "artifact_lane": artifact_lane.as_str(),
                "artifact_complete": outcome.complete,
                "directories_reclaimed": outcome.directories_reclaimed,
                "trash_confirmed": checkout_trash.confirmed_this_pass,
                "trash_deletable": checkout_trash.deletable,
                "trash_pending": checkout_trash.pending,
                "trash_stale_pending": checkout_trash.stale_pending,
                "trash_dropped_missing": checkout_trash.dropped_missing_this_pass,
                "trash_confirmed_dropped_missing": checkout_trash.confirmed_dropped_missing_this_pass,
                "trash_identity_changed": checkout_trash.identity_changed,
                "trash_rebound": checkout_trash.rebound_this_pass,
                "trash_rebind_refused": checkout_trash.rebind_refused_this_pass,
                "trash_rebind_proven_old_devices_mixed": checkout_trash
                    .rebind_proven_old_devices_mixed_this_pass,
                "trash_failing": checkout_trash.failing,
                "trash_in_use": checkout_trash.in_use,
            }),
        );
        // The launcher admits artifact, checkout-cleanup and compaction work.
        // A compact-only backlog must not depend on a checkout-cleanup request.
        crate::warn_unrecorded(
            "start deferred artifact or checkout recovery worker",
            self.maybe_start_artifact_sweep_worker(false),
        );
        Ok(ArtifactSweepReport {
            at_ms: now_ms(),
            scope: ArtifactSweepScope::Drain.label(),
            directories_reclaimed: outcome.directories_reclaimed,
            entries_reclaimed: outcome.entries_reclaimed,
            observed_logical_file_bytes: outcome.observed_logical_file_bytes,
            preparation_cache_bytes_reclaimed: outcome.preparation_cache_bytes_reclaimed,
            bytes_accounting_complete: outcome.bytes_accounting_complete,
            blockers: outcome.blockers,
            headroom_threshold_bytes: artifact_sweep_headroom_threshold(
                policy.artifact_sweep_headroom_bytes,
            ),
            complete: outcome.complete,
            budget_ms,
            disk_pressured: urgency == crate::disk_headroom::SweepUrgency::Pressured,
            legacy_unscoped_state: self.legacy_artifact_sweep_state(),
            artifact_lane,
            checkout_trash,
            auto_cleanup: outcome.auto_cleanup,
        })
    }

    /// Continue an unfinished artifact sweep with the full budget, if one is pending.
    /// `finish` pays the deferred artifact work while leaving the separate
    /// whole-checkout cleanup lane to the general sweep scopes.
    pub(crate) fn continue_artifact_sweep_backlog(
        &mut self,
    ) -> Result<Option<ArtifactSweepOutcome>, BrokerOpError> {
        if !self.artifact_sweep_backlog_pending()? {
            return Ok(None);
        }
        let policy = load_retention_policy(self.main_root())?;
        self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::FinishDrain)
            .map(Some)
    }

    /// Persist an automatic recovery request when an admission failure or an
    /// unfinished bounded sweep has exposed durable cache backlog. The marker
    /// is intentionally separate from the cadence/cursor state: normal broker
    /// opens can request a worker without pretending that the foreground pass
    /// finished or resetting its resume point.
    /// Record the durable request without launching the detached process.
    /// Preparation uses this while holding its shared-cache lease, then starts
    /// the worker only after the lease has been released successfully.
    pub(crate) fn persist_artifact_sweep_recovery_request(&mut self) -> Result<(), BrokerOpError> {
        let prior = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // Treat every pressure refusal as a fresh generation. The worker
        // compares this token before clearing its request, so a new refusal
        // racing the end of a complete lap cannot disappear.
        let requested_at = now_ms().max(prior.saturating_add(1)).max(1);
        self.artifact_sweep_meta_set(
            ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
            &requested_at.to_string(),
        )?;
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")?;
        // Someone found work or needs space now: the worker's cache lane does
        // not rest, and a lap in progress may have passed that session.
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
        Ok(())
    }
}

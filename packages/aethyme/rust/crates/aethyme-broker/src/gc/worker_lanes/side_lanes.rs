//! Side lanes for trash and retirement.

use super::*;

impl Broker {
    /// Start the catch-up lane process (`broker gc __trash-catchup`),
    /// detached like this worker, at unthrottled disk I/O (it raises its
    /// own policy). `true` when it was started. `when` names the point of
    /// the worker run, for telemetry.
    pub(in super::super) fn start_checkout_trash_catchup_lane(
        &mut self,
        worker_started: Instant,
        when: &'static str,
    ) -> bool {
        let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
        if !self.checkout_trash_catchup_wanted(host_dir.as_deref()) {
            return false;
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_lane_runtime_unverified",
                Duration::ZERO,
            );
            return false;
        };
        let root = self.main_root().to_path_buf();
        let Ok(canonical_root) = std::fs::canonicalize(&root) else {
            return false;
        };
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let Ok(mut command) = self.detached_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
            &["broker", "gc", TRASH_CATCHUP_ACTION],
        ) else {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_lane_storage_context",
                Duration::ZERO,
            );
            return false;
        };
        let worker_started_ms = now_ms().saturating_sub(
            i64::try_from(worker_started.elapsed().as_millis()).unwrap_or(i64::MAX),
        );
        command.env(
            TRASH_CATCHUP_WORKER_STARTED_ENV,
            worker_started_ms.to_string(),
        );
        configure_artifact_worker_process_group(&mut command);
        match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(_child) => {
                crate::phase_telemetry::add("checkout_trash_catchup_lane_spawned", Duration::ZERO);
                crate::phase_telemetry::attach(
                    "checkout_trash_catchup_spawn",
                    serde_json::json!({
                        "when": when,
                        "after_worker_start_ms": u64::try_from(worker_started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                    }),
                );
                true
            }
            Err(_) => {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_lane_spawn_failed",
                    Duration::ZERO,
                );
                false
            }
        }
    }

    /// Start the checkout retirement lane process (`broker gc
    /// __retire-lane`), detached like this worker, when this worker may
    /// (the same gates as the trash catch-up lane) and
    /// `checkout_retirement_lane_needed` says closed checkouts wait with no
    /// lane process of this repository alive. `true` when it was started.
    pub(in super::super) fn start_checkout_retirement_lane(&mut self) -> bool {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
            || artifact_worker_post_boot_hold_now().is_some()
        {
            return false;
        }
        let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
        let Some(host_dir) = host_dir else {
            return false;
        };
        if !self.checkout_retirement_lane_needed(&host_dir) {
            return false;
        }
        // A lane started from a worker that cannot list processes (a worker
        // inherited from a sandboxed agent command) would inherit the same
        // sandbox and judge nothing: probe once, and leave the lane to an
        // unsandboxed worker (the managed GC sweep's, or one an operator's
        // command starts). A probe that only ran out of time still starts
        // it: the lane runs at normal disk priority and retries longer.
        if self.checkout_retirement_listing_refused() {
            return false;
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            crate::phase_telemetry::add(
                "checkout_retirement_lane_runtime_unverified",
                Duration::ZERO,
            );
            return false;
        };
        let Ok(canonical_root) = std::fs::canonicalize(self.main_root()) else {
            return false;
        };
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let Ok(mut command) = self.detached_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
            &["broker", "gc", RETIRE_LANE_ACTION],
        ) else {
            crate::phase_telemetry::add("checkout_retirement_lane_storage_context", Duration::ZERO);
            return false;
        };
        configure_artifact_worker_process_group(&mut command);
        match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(_child) => {
                crate::phase_telemetry::add("checkout_retirement_lane_spawned", Duration::ZERO);
                true
            }
            Err(_) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_lane_spawn_failed",
                    Duration::ZERO,
                );
                false
            }
        }
    }

    /// The detached worker's measurement lane, under the host-wide
    /// measurement slot. Its request stays durable when it cannot finish.
    pub(in super::super) fn run_preparation_cache_measurement_worker_lane(&mut self) {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
        {
            return;
        }
        let Ok(_turn) = coordination::auxiliary("measurement.lock") else {
            return;
        };
        crate::warn_unrecorded(
            "measure the shared preparation cache",
            self.run_preparation_cache_measurement_lane(
                measurement_host_lock_directory().as_deref(),
            ),
        );
    }

    /// Start the detached worker for a queued shared preparation cache
    /// measurement. Best effort: the request is durable, and the next broker
    /// open admits the worker if this launch does not happen.
    pub(crate) fn start_preparation_cache_measurement_worker(&mut self) {
        crate::warn_unrecorded(
            "start the shared preparation cache measurement worker",
            self.maybe_start_artifact_sweep_worker(false),
        );
    }
}

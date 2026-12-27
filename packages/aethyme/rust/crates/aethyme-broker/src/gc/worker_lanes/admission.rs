//! Whether a worker is admitted.

use super::*;

impl Broker {
    /// The admission checks and launch after the process-level suppression
    /// checks: separate so tests reach the due checks and the pacing.
    pub(in super::super) fn admit_artifact_sweep_worker(
        &mut self,
        root: &Path,
        pressure_request: bool,
    ) -> Result<(), BrokerOpError> {
        let root = root.to_path_buf();
        // A live worker makes the due checks moot: nothing below may start a
        // second one, and a request that is due stays durable for the open
        // after the worker exits. Most opens on a busy repository found the
        // worker running and spent 57 ms (median, 0.8.134) learning so.
        if self.worker_admission_coalesced_into_live_worker(&root)? {
            return Ok(());
        }
        let due_checks = crate::phase_telemetry::span("worker_admission_due_checks");
        let artifact_pending = self.artifact_sweep_backlog_pending()?
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(&root);
        let checkout_cleanup_pending = self.auto_checkout_cleanup_recovery_requested()?;
        let session_retirement_pending = self.session_retirement_recovery_requested()?;
        let compact_pending = self.compact_checkout_work_pending()?;
        // Recorded count only: listing checkouts is too slow for an open.
        let removal_trigger = self.checkout_removal_trigger_due(now_ms())?;
        let capacity_removal_due = removal_trigger.is_some();
        // A worker that cannot start must not be retried for steady removal
        // on every broker open.
        let steady_removal_due = removal_trigger == Some(CheckoutRemovalTrigger::Steady);
        // A queued shared preparation cache measurement (one metadata read).
        let measurement_due = self.shared_cache_measurement_due(now_ms());
        // Closed checkouts to retire or trash to drain (one metadata read).
        let checkout_retirement_due = self.checkout_retirement_due(now_ms());
        // The main-checkout sync timer (one metadata read; claimed at most
        // once per interval, so a worker that cannot start is not retried on
        // every open). A sandboxed worker cannot move the checkout, so a
        // sandboxed command leaves the slot for another one.
        let main_checkout_sync_due = !crate::sandbox_context::current_process_sandboxed()
            && crate::main_checkout_sync::claim_timer_slot(self.store_ref(), &root, now_ms());
        if !(artifact_pending
            || checkout_cleanup_pending
            || session_retirement_pending
            || compact_pending
            || capacity_removal_due
            || measurement_due
            || checkout_retirement_due
            || main_checkout_sync_due)
        {
            return Ok(());
        }
        let now = now_ms();
        let mut artifact_due = artifact_pending;
        let checkout_cleanup_due =
            checkout_cleanup_pending && !self.auto_checkout_cleanup_retry_pending(now)?;
        let session_retirement_due =
            session_retirement_pending && self.session_retirement_due_generation(now)?.is_some();
        let compact_due = compact_pending && self.compact_checkout_work_due(now)?;
        if !pressure_request {
            let namespace = self.artifact_sweep_namespace()?.to_string();
            artifact_due &= !worker_retry_pending(self.store(), &namespace, now)?;
            artifact_due = artifact_due && !self.artifact_sweep_worker_resting(now)?;
        }
        // A pressure request alone never admits a worker: it only marks the
        // trigger list below.
        let due = AdmissionDue {
            pressure_request: false,
            artifact_due,
            checkout_cleanup_due,
            session_retirement_due,
            compact_due,
            removal_trigger,
            measurement_due,
            checkout_retirement_due,
            main_checkout_sync_due,
        };
        if due.triggers().is_empty() {
            return Ok(());
        }
        let triggers = AdmissionDue {
            pressure_request,
            ..due
        }
        .triggers();
        drop(due_checks);
        if self.unattended_pass_paced(&triggers) {
            return Ok(());
        }
        if !pressure_request && self.worker_left_to_unsandboxed_command(now) {
            crate::phase_telemetry::add("worker_admission_left_to_unsandboxed", Duration::ZERO);
            return Ok(());
        }
        let _launch = crate::phase_telemetry::span("worker_admission_launch");
        // One detached worker for the whole host. The request is already
        // durable: the next open after that worker exits serves it.
        // The directory is this broker's own captured host state (unit tests
        // inject theirs through the thread-local seam instead).
        #[cfg(test)]
        let worker_directory = host_deleter_lock_directory();
        #[cfg(not(test))]
        let worker_directory = self
            .storage_context()
            .host_state_dir
            .as_ref()
            .map(|directory| directory.join("run"));
        if host_artifact_worker_is_running_in(worker_directory) {
            coordination::note("late_host_busy");
            crate::phase_telemetry::add("worker_admission_host_worker_running", Duration::ZERO);
            return Ok(());
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        };
        let Some(lock) = try_artifact_sweep_worker_lock(&root)? else {
            // This repository's worker is alive (running, coalescing or
            // queued for the host deleter). It reads the backlog after this
            // request became durable or re-reads it after its lanes; anything
            // it misses stays durable for the next open. Never start a second.
            crate::warn_unrecorded(
                "count coalesced artifact worker request",
                self.record_coalesced_artifact_worker_request(),
            );
            return Ok(());
        };
        if !artifact_worker_runtime_is_aligned() {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_pair_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_pair_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_pair_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_pair_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        }
        let canonical_root =
            std::fs::canonicalize(&root).map_err(|source| crate::BrokerError::Io {
                path: root.clone(),
                source,
            })?;
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let mut command = match self.artifact_sweep_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
        ) {
            Ok(command) => command,
            Err(_) => {
                if steady_removal_due {
                    self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
                }
                if artifact_due {
                    self.defer_artifact_sweep_worker("storage_context_unavailable")?;
                }
                if checkout_cleanup_due {
                    self.defer_auto_checkout_cleanup_worker("storage_context_unavailable")?;
                }
                if session_retirement_due {
                    self.defer_session_retirement_worker(
                        "session_retirement_storage_context_unavailable",
                    )?;
                }
                if compact_due {
                    self.defer_auto_compact_checkout_worker(
                        "compact_checkout_storage_context_unavailable",
                        AUTO_COMPACT_BACKFILL_RETRY_MS,
                    )?;
                }
                return Ok(());
            }
        };
        command.env(pass_pacing::TRIGGER_ENV, triggers.join(","));
        configure_artifact_worker_process_group(&mut command);
        // Under the process-wide spawn lock: the worker lives for minutes and
        // must not inherit a pipe another thread is spawning a child with.
        let _child = match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(child) => child,
            Err(error) => {
                if steady_removal_due {
                    self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
                }
                if artifact_due {
                    self.defer_artifact_sweep_worker(&format!("worker_launch_failed: {error}"))?;
                }
                if checkout_cleanup_due {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "worker_launch_failed: {error}"
                    ))?;
                }
                if session_retirement_due {
                    self.defer_session_retirement_worker(&format!(
                        "session_retirement_worker_launch_failed: {error}"
                    ))?;
                }
                if compact_due {
                    self.defer_auto_compact_checkout_worker(
                        &format!("compact_checkout_worker_launch_failed: {error}"),
                        AUTO_COMPACT_BACKFILL_RETRY_MS,
                    )?;
                }
                return Ok(());
            }
        };
        if self.sandboxed_worker_wait().is_some() {
            crate::warn_unrecorded(
                "end the wait for an unsandboxed cleanup worker",
                self.store_ref().meta_set(SANDBOXED_WORKER_WAIT_KEY, ""),
            );
        }
        // The advisory lock is intentionally content-free. Writing a PID
        // here could truncate another file if the lock path were hard-linked
        // between validation and open. Dropping the parent lock lets the
        // child (which already exists and is blocked on the same OS lock) take
        // over without a PID race.
        drop(lock);
        // Keep the dispatch ticket through the launch gap. Only the detached
        // checker is allowed to wait. Never wait holding the repository lock.
        coordination::acknowledge_launch(self.storage_context().host_state_dir.as_deref());
        Ok(())
    }
}

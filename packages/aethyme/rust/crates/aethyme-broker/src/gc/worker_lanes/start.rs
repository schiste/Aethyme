//! Starting a detached worker.

use super::*;

impl Broker {
    /// Launch recovery after the request is durable and any conflicting
    /// preparation lease has been released.
    pub(crate) fn start_artifact_sweep_recovery_worker(&mut self) -> Result<(), BrokerOpError> {
        self.maybe_start_artifact_sweep_worker(true)?;
        Ok(())
    }

    /// Build the continuation command without changing which database it opens.
    /// The private worker rejects test database overrides, so omit the pin only
    /// after the child's real no-override resolver proves the same database.
    pub(crate) fn artifact_sweep_worker_command(
        &mut self,
        router: &Path,
        canonical_root: &Path,
        gate_scope: Option<&std::ffi::OsStr>,
    ) -> Result<Command, BrokerOpError> {
        self.detached_worker_command(
            router,
            canonical_root,
            gate_scope,
            &["broker", "gc", "__continue-artifacts"],
        )
    }

    /// A detached worker process (`args`, then the repository root) bound
    /// to the same broker database as this one.
    pub(in super::super) fn detached_worker_command(
        &mut self,
        router: &Path,
        canonical_root: &Path,
        gate_scope: Option<&std::ffi::OsStr>,
        args: &[&str],
    ) -> Result<Command, BrokerOpError> {
        let child_database = crate::gate_database::resolve(canonical_root, None, gate_scope)
            .map_err(|reason| BrokerOpError::InvalidStorageContext {
                reason: reason.into(),
            })?;
        if self.store().db_path() != child_database {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "automatic recovery cannot omit a non-default broker database binding"
                    .into(),
            });
        }
        let mut command = Command::new(router);
        command
            .args(args)
            .arg(canonical_root)
            .current_dir(canonical_root)
            .env(ARTIFACT_SWEEP_WORKER_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.configure_storage_context_for_child(&mut command)?;
        command.env_remove(crate::BROKER_DB_ENV);
        // Pass the same scope snapshot used by the equality proof.
        match gate_scope {
            Some(scope) => command.env(crate::gate_database::SCOPE_ENV, scope),
            None => command.env_remove(crate::gate_database::SCOPE_ENV),
        };
        Ok(command)
    }

    /// Launch the installed router as a detached, request-scoped continuation.
    /// The OS advisory lock is the singleton; its file stays content-free.
    pub(in super::super) fn maybe_start_artifact_sweep_worker(
        &mut self,
        pressure_request: bool,
    ) -> Result<(), BrokerOpError> {
        #[cfg(test)]
        tests::ARTIFACT_WORKER_ADMISSION_ATTEMPTS
            .with(|attempts| attempts.borrow_mut().push(pressure_request));
        {
            let _span = crate::phase_telemetry::span("worker_admission_cleanup_outbox");
            self.reconcile_checkout_cleanup_outbox()?;
        }
        let root = self.main_root().to_path_buf();
        if crate::host_state::path_is_ephemeral(&root) || artifact_worker_process_is_suppressed() {
            return Ok(());
        }
        {
            let _span = crate::phase_telemetry::span("worker_admission_compact_backfill");
            self.reconcile_compact_checkout_backfill()?;
        }
        self.admit_artifact_sweep_worker(&root, pressure_request)
    }
}

//! Entry points of guarded execution.

use super::*;

impl Broker {
    /// Run a command inside a session worktree and fail the guard when it
    /// changes paths outside explicit leases. Both newly dirty paths and
    /// content changes to paths that were already dirty are attributed to
    /// the command. Its exit status remains separate so callers can
    /// distinguish command failure from ownership failure.
    pub fn guarded_exec(
        &mut self,
        session_id: i64,
        command: &[String],
    ) -> Result<GuardedExecReport, BrokerOpError> {
        self.guarded_exec_with_env(session_id, command, &[])
    }

    /// Run CLI guarded exec with its existing automatic mode by default. The
    /// explicit non-interactive opt-in forces process-group supervision; JSON
    /// mode moves child stdout to stderr so the final report remains one JSON
    /// document. All other child stdio behavior is preserved.
    pub(crate) fn guarded_exec_for_cli(
        &mut self,
        session_id: i64,
        command: &[String],
        force_supervised: bool,
        json_mode: bool,
        requested_timeout: Option<std::time::Duration>,
    ) -> Result<GuardedExecCliReport, BrokerOpError> {
        let mode = select_guarded_exec_mode(
            force_supervised,
            crate::inline_exec_supervisor::generic_exec_mode,
        );
        let supervised_timeout =
            crate::inline_exec_supervisor::select_guarded_exec_timeout(&mode, requested_timeout)
                .map_err(|reason| BrokerOpError::GuardedExecTimeoutRequiresSupervision {
                    session_id,
                    reason: format!(
                        "{reason}; add --non-interactive only when the command does not need terminal interaction"
                    ),
                })?
                .unwrap_or(crate::inline_exec_supervisor::DEFAULT_GUARDED_EXEC_TIMEOUT);
        let stdout = if json_mode {
            std::process::Stdio::from(std::io::stderr())
        } else {
            std::process::Stdio::inherit()
        };
        let (report, receipt_id, command_ran) = self
            .guarded_exec_with_env_heartbeat_mode_and_output(
                session_id,
                command,
                &[],
                || Ok(()),
                move || mode,
                GuardedExecOptions {
                    stdout,
                    supervised_timeout,
                    record_receipt: true,
                },
            )?;
        let receipt_id = receipt_id.expect("CLI guarded exec always records a receipt");
        Ok(GuardedExecCliReport {
            report,
            receipt_id,
            command_ran,
        })
    }

    pub(crate) fn guarded_exec_with_env(
        &mut self,
        session_id: i64,
        command: &[String],
        environment: &[(String, String)],
    ) -> Result<GuardedExecReport, BrokerOpError> {
        self.guarded_exec_with_env_and_heartbeat(session_id, command, environment, || Ok(()))
    }

    pub(crate) fn guarded_exec_with_env_and_heartbeat<F>(
        &mut self,
        session_id: i64,
        command: &[String],
        environment: &[(String, String)],
        heartbeat: F,
    ) -> Result<GuardedExecReport, BrokerOpError>
    where
        F: FnMut() -> Result<(), BrokerOpError>,
    {
        self.guarded_exec_with_env_heartbeat_and_mode(
            session_id,
            command,
            environment,
            heartbeat,
            crate::inline_exec_supervisor::generic_exec_mode,
        )
    }
}

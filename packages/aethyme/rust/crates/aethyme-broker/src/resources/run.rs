//! Running a command under a lease.

use super::*;

impl HostResourceCoordinator {
    /// Reclaim capacity held by quarantined leases whose holder process is
    /// provably gone. This is an explicit independent trigger: a scheduler or
    /// operator can run it without waiting for another acquisition to arrive.
    /// Named allocations stay quarantined until exact cleanup is reviewed.
    pub fn reap_dead_holders(&mut self) -> Result<HostResourceReapReport, HostResourceError> {
        self.reap_dead_holders_with_diagnostics()
            .map(|report| report.report)
    }

    /// Reap dead holders and report quarantined candidates that were retained
    /// because their holder process was not proven gone.
    pub fn reap_dead_holders_with_diagnostics(
        &mut self,
    ) -> Result<HostResourceReapReportWithDiagnostics, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let report = quarantine_reclaimable_with_diagnostics(&tx, now)?;
        tx.commit()?;
        Ok(report)
    }

    /// Run an existing command under a complete host-resource lifecycle.
    /// Ownership credentials remain in this process; the child receives only
    /// public allocation values plus lease id and generation.
    pub fn run_supervised<F>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        command: &[String],
        cleanup_command: Option<&str>,
        cwd: &Path,
        event: F,
    ) -> Result<HostResourceRunReport, HostResourceRunError>
    where
        F: FnMut(&str),
    {
        self.run_supervised_with_environment(
            request,
            wait,
            command,
            cleanup_command,
            cwd,
            |_grant| Ok(BTreeMap::new()),
            event,
        )
    }

    /// Run a command under a complete host-resource lifecycle, preparing
    /// supplemental environment values after acquisition has selected the
    /// actual allocations. This is the narrow hook consumers need when a
    /// child-facing value depends on the granted port or namespace.
    ///
    /// On Unix, requested cleanup runs only after the command's original
    /// process group is observed absent. This bounded check cannot see a
    /// descendant that deliberately leaves that group, for example with
    /// `setsid` or `setpgid`. On other platforms, group quiescence cannot be
    /// proven and the lease is retained in quarantine.
    #[allow(clippy::too_many_arguments)]
    pub fn run_supervised_with_environment<F, P>(
        &mut self,
        request: &HostResourceRequest,
        wait: std::time::Duration,
        command: &[String],
        cleanup_command: Option<&str>,
        cwd: &Path,
        prepare_environment: P,
        event: F,
    ) -> Result<HostResourceRunReport, HostResourceRunError>
    where
        F: FnMut(&str),
        P: FnMut(&HostResourceGrant) -> Result<BTreeMap<String, String>, std::io::Error>,
    {
        self.run_supervised_with_environment_observed(
            request,
            wait,
            command,
            cleanup_command,
            cwd,
            prepare_environment,
            event,
            |_, _| {},
        )
    }
}

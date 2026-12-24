//! The inputs gate selection works from.

use super::*;

impl Broker {
    pub(in super::super) fn gate_inputs(
        &mut self,
        session_id: i64,
    ) -> Result<(GitRepo, Vec<crate::gates::Gate>, Vec<String>), BrokerOpError> {
        self.warn_base_failure_incidents();
        // Gate commands for this session get its scratch directory
        // (`AETHYME_SESSION_SCRATCH_DIR`) and, unless the repository opted
        // out, a temp directory inside it per command
        // (`crate::command_temp`), both resolved here, in this process.
        self.ensure_session_scratch(session_id);
        self.remember_command_temp_policy(session_id);
        self.gate_inputs_with_integrity(session_id, true)
    }

    /// Read-only gate selection does not rebuild graph artifacts in the
    /// repository-wide verification slot. Execution records that verdict
    /// before its gates run. Selection therefore never reports graph
    /// integrity, and graph-backed semantic advice on this path reads the
    /// graph without exact-tree verification. That advice is only advisory,
    /// and no gate runs on it.
    pub(in super::super) fn gate_selection_inputs(
        &mut self,
        session_id: i64,
    ) -> Result<(GitRepo, Vec<crate::gates::Gate>, Vec<String>), BrokerOpError> {
        let (checkout, gates, changed, _) = self.gate_selection_inputs_with_timings(session_id)?;
        Ok((checkout, gates, changed))
    }

    pub(in super::super) fn gate_selection_inputs_with_timings(
        &mut self,
        session_id: i64,
    ) -> Result<
        (
            GitRepo,
            Vec<crate::gates::Gate>,
            Vec<String>,
            AffectedGatePhaseTimings,
        ),
        BrokerOpError,
    > {
        let timeout_generation_before = crate::git::git_timeout_generation();
        let phase_started = std::time::Instant::now();
        let (result, deadline_expired) = crate::git::with_git_deadline(
            std::time::Duration::from_millis(GATES_AFFECTED_PHASE_BUDGET_MS),
            || {
                let result = (|| {
                    let graph_read_started = std::time::Instant::now();
                    let session = self.store.session(session_id)?;
                    let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
                    let graph_read_before_manifest = graph_read_started.elapsed();

                    let manifest_started = std::time::Instant::now();
                    let config_root = checkout.root().to_path_buf();
                    let gates = self.load_and_sync_gates_from(&config_root)?;
                    let manifest_ms = manifest_started.elapsed().as_millis() as u64;

                    let diff_started = std::time::Instant::now();
                    let base = self
                        .session_change_base(&checkout)
                        .or(session.diff_base)
                        .unwrap_or_else(|| "HEAD".to_string());
                    let changed = checkout.changed_files(&base)?;
                    let graph_read_ms = graph_read_before_manifest
                        .saturating_add(diff_started.elapsed())
                        .as_millis() as u64;

                    // This inspection route intentionally skips `record_graph_integrity`;
                    // no repository-wide graph-integrity lock is acquired or waited on.
                    let phase_timings_ms = AffectedGatePhaseTimings {
                        graph_read: graph_read_ms,
                        manifest: manifest_ms,
                        selection: 0,
                        lock_wait: 0,
                    };
                    Ok((checkout, gates, changed, phase_timings_ms))
                })();
                let deadline_expired = crate::git::active_git_deadline()
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline);
                (result, deadline_expired)
            },
        );

        if deadline_expired || crate::git::git_timeout_generation() != timeout_generation_before {
            return Err(GitError::timed_out_running(
                "gates affected input selection",
                None,
                phase_started,
                true,
                std::time::Duration::from_millis(GATES_AFFECTED_PHASE_BUDGET_MS),
            )
            .into());
        }

        result
    }

    pub(in super::super) fn gate_inputs_with_integrity(
        &mut self,
        session_id: i64,
        check_graph_integrity: bool,
    ) -> Result<(GitRepo, Vec<crate::gates::Gate>, Vec<String>), BrokerOpError> {
        let session = self.store.session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        if check_graph_integrity {
            self.record_graph_integrity(&checkout, Some(session_id))?;
        }
        let config_root = checkout.root().to_path_buf();
        let gates = self.load_and_sync_gates_from(&config_root)?;
        let base = self
            .session_change_base(&checkout)
            .or(session.diff_base)
            .unwrap_or_else(|| "HEAD".to_string());
        let changed = checkout.changed_files(&base)?;
        Ok((checkout, gates, changed))
    }
}

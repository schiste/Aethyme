//! Opening a broker for root recovery or cleanup resolution.

use super::*;

impl Broker {
    /// Open for explicit worktree-root recovery without running startup
    /// maintenance. Recovery plans and confirmed applies may inspect a valid
    /// but incomplete repository UUID marker publication; ordinary and
    /// read-only opens remain strict and non-repairing.
    pub(crate) fn open_for_explicit_worktree_root_recovery(
        path_inside_repo: &Path,
    ) -> Result<Self, BrokerOpError> {
        Self::open_for_explicit_worktree_root_recovery_with_options(
            path_inside_repo,
            BrokerOpenOptions::default(),
        )
    }

    pub(crate) fn open_for_explicit_worktree_root_recovery_with_options(
        path_inside_repo: &Path,
        options: BrokerOpenOptions,
    ) -> Result<Self, BrokerOpError> {
        let mut storage_context = BrokerStorageContext::capture(options);
        storage_context.ensure_valid()?;
        let here = GitRepo::discover(path_inside_repo)?;
        let main_root = here.main_root()?;
        let repo = GitRepo::discover(&main_root)?;
        storage_context.bind_repository(&repo)?;
        let store = BrokerStore::open_for_explicit_root_recovery(&main_root)?;
        Ok(Self {
            repo,
            store,
            main_root,
            graph_impact_provider: Box::new(GraphStoreImpactProvider),
            storage_context,
            host_operation_db_path: None,
            worktree_root_override: None,
            agent_supervisor_executable: None,
            preparation_stdout: crate::preparation::step_output::Forward::Stdout,
            collaboration_state_override: None,
            landing_deadline: std::cell::Cell::new(None),
            landing_verdicts: std::cell::RefCell::default(),
            cleanup_ownership_reproof: std::cell::Cell::new(None),
            remote_heads: std::cell::RefCell::new(None),
            main_common_dir: std::cell::OnceCell::new(),
            artifact_sweep_namespace: std::cell::OnceCell::new(),
            #[cfg(test)]
            submission_plan_test_observer: None,
            #[cfg(test)]
            worktree_lifecycle_test_observer: None,
        })
    }

    /// Open for explicit cleanup planning or apply without running unrelated
    /// autonomous GC maintenance. Normal writable-open recovery and any
    /// already-confirmed GC journal retain their usual handling.
    pub(crate) fn open_for_cleanup_resolve(path_inside_repo: &Path) -> Result<Self, BrokerOpError> {
        Self::open_for_cleanup_resolve_with_options(path_inside_repo, BrokerOpenOptions::default())
    }

    pub(crate) fn open_for_cleanup_resolve_with_options(
        path_inside_repo: &Path,
        options: BrokerOpenOptions,
    ) -> Result<Self, BrokerOpError> {
        Self::open_with_graph_impact_provider_and_options_for_gc_maintenance(
            path_inside_repo,
            GraphStoreImpactProvider,
            options,
            StartupGcMaintenance::ConfirmedJournalOnly,
        )
    }
}

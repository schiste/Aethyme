//! Snapshot and compatibility-backfill opens.

use super::*;

impl Broker {
    /// Open a broker for compatibility diagnostics without changing the
    /// repository database, contracts, prepared operations, events, or refs.
    /// Readable older storage is copied and migrated only in a temporary
    /// snapshot owned by this broker instance.
    pub fn open_snapshot(path_inside_repo: &Path) -> Result<Self, BrokerOpError> {
        let _span = crate::phase_telemetry::span("broker_open_snapshot");
        let mut storage_context = BrokerStorageContext::capture(BrokerOpenOptions::default());
        storage_context.ensure_valid()?;
        let here = GitRepo::discover(path_inside_repo)?;
        let main_root = here.main_root()?;
        let repo = GitRepo::discover(&main_root)?;
        storage_context.bind_repository(&repo)?;
        let store = BrokerStore::open_snapshot_in_repo(&main_root)?;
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

    /// Observe current coordination state without startup recovery, GC, or
    /// initialization. Keep the same strict durable root identity checks.
    pub(crate) fn open_status_snapshot(path_inside_repo: &Path) -> Result<Self, BrokerOpError> {
        let broker = Self::open_snapshot(path_inside_repo)?;
        broker.validate_bound_repository_worktree_root()?;
        Ok(broker)
    }

    /// Open only far enough to migrate compatible broker storage and backfill
    /// the immutable contract of live pre-v9 sessions. The CLI uses this for
    /// an explicitly requested session continuation; unlike normal open it
    /// does not reconcile prepared shared operations before compatibility has
    /// authorized the command itself.
    pub fn open_for_compatibility_backfill(path_inside_repo: &Path) -> Result<Self, BrokerOpError> {
        Self::open_for_compatibility_backfill_with_options(
            path_inside_repo,
            BrokerOpenOptions::default(),
        )
    }

    pub(crate) fn open_for_compatibility_backfill_with_options(
        path_inside_repo: &Path,
        options: BrokerOpenOptions,
    ) -> Result<Self, BrokerOpError> {
        let mut storage_context = BrokerStorageContext::capture(options);
        storage_context.ensure_valid()?;
        let here = GitRepo::discover(path_inside_repo)?;
        let main_root = here.main_root()?;
        let repo = GitRepo::discover(&main_root)?;
        storage_context.bind_repository(&repo)?;
        let store = BrokerStore::open_in_repo(&main_root)?;
        let mut broker = Self {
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
        };
        // Opening a schema-54 database with a legacy_unbound row does not run
        // root-dependent startup maintenance. It must not initialize a shared
        // preparation-cache root or recover from a root selected from today's
        // environment. Those writes resume only after a reviewed binding exists.
        if broker.validate_bound_repository_worktree_root()?.is_none() {
            return Ok(broker);
        }
        broker
            .storage_context
            .initialize_preparation_cache_root(&broker.repo)?;
        broker.backfill_live_repository_contracts()?;
        Ok(broker)
    }
}

//! The one open that the mutable constructors share.

use super::*;

impl Broker {
    pub(super) fn open_with_graph_impact_provider_and_options_for_gc_maintenance(
        path_inside_repo: &Path,
        graph_impact_provider: impl GraphImpactProvider + 'static,
        options: BrokerOpenOptions,
        startup_gc_maintenance: StartupGcMaintenance,
    ) -> Result<Self, BrokerOpError> {
        let mut storage_context = BrokerStorageContext::capture(options);
        storage_context.ensure_valid()?;
        let (repo, main_root) = {
            let _span = crate::phase_telemetry::span("broker_open_repository_discovery");
            let here = GitRepo::discover(path_inside_repo)?;
            let main_root = here.main_root()?;
            let repo = GitRepo::discover(&main_root)?;
            (repo, main_root)
        };
        {
            let _span = crate::phase_telemetry::span("broker_open_storage_binding");
            storage_context.bind_repository(&repo)?;
        }
        let store = {
            let _span = crate::phase_telemetry::span("broker_open_database");
            BrokerStore::open_in_repo(&main_root)?
        };
        let mut broker = Self {
            repo,
            store,
            main_root,
            graph_impact_provider: Box::new(graph_impact_provider),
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
        let setup = crate::phase_telemetry::span("broker_open_policy_and_preparation");
        // Fresh staged stores already have a repository-scoped bootstrap
        // identity, so a separate pinned cache root can be initialized without
        // selecting or creating a worktree root. Legacy-unbound stores defer
        // this initialization and root maintenance.
        // Each step has its own span: a stalled open (hours in this phase on
        // the busiest repository, with almost no CPU) is attributed to the
        // step that waited, not to the phase.
        let validated_root = {
            let _span = crate::phase_telemetry::span("open_worktree_root_validation");
            broker.validate_bound_repository_worktree_root()?
        };
        if validated_root.is_none() {
            let binding = broker.store.repository_worktree_binding()?;
            if binding.state
                == crate::store::repository_binding::RepositoryWorktreeBindingState::FreshUnbound
                && binding.origin
                    == Some(
                        crate::store::repository_binding::RepositoryWorktreeBindingOrigin::Fresh,
                    )
            {
                let _span = crate::phase_telemetry::span("open_preparation_cache_root");
                broker
                    .storage_context
                    .initialize_preparation_cache_root(&broker.repo)?;
            }
            // The committed collaboration capture fence is independent of
            // worktree-root binding and must also protect unbound stores.
            let _span = crate::phase_telemetry::span("open_collaboration_fence");
            broker.collaboration_fence_state(FenceTrigger::Open);
            return Ok(broker);
        }
        {
            let _span = crate::phase_telemetry::span("open_preparation_cache_root");
            broker
                .storage_context
                .initialize_preparation_cache_root(&broker.repo)?;
        }
        // Fence pre-#660 binaries out of a repository whose committed config
        // requires collaboration capture. Best effort: the open never fails
        // because of it.
        {
            let _span = crate::phase_telemetry::span("open_collaboration_fence");
            broker.collaboration_fence_state(FenceTrigger::Open);
        }
        drop(setup);
        let _recovery = crate::phase_telemetry::span("broker_open_recovery");
        {
            let _span = crate::phase_telemetry::span("open_contract_backfill");
            broker.backfill_live_repository_contracts()?;
        }
        // Record outcomes a busy database could not take when their child
        // exited, before anything reads rows that may still say running.
        {
            let _span = crate::phase_telemetry::span("open_operation_outcome_replay");
            crate::warn_unrecorded(
                "replay pending coordinated operation outcomes",
                broker.replay_operation_outcome_journals("broker_open"),
            );
        }
        {
            let _span = crate::phase_telemetry::span("open_prepared_operation_reap");
            broker.reap_abandoned_prepared_operations()?;
        }
        // A repeatable fetch whose outcome is still unresolved can be retried
        // at the next write-lock boundary.
        {
            let _span = crate::phase_telemetry::span("open_repeatable_fetch_recovery");
            crate::warn_unrecorded(
                "auto-resolve interrupted repeatable fetches",
                broker.auto_resolve_abandoned_repeatable_fetches(),
            );
        }
        {
            let _span = crate::phase_telemetry::span("open_integration_reconciliation");
            broker.recover_prepared_reconciliation()?;
        }
        // Best effort: only an already-confirmed journal may be resumed here.
        // If current eligibility or an older journal's missing fingerprint
        // prevents continuation, leave the journal for explicit review and
        // report the refusal instead of hiding it.
        {
            let _span = crate::phase_telemetry::span("open_gc_maintenance");
            match startup_gc_maintenance {
                StartupGcMaintenance::Full => {
                    crate::warn_unrecorded("resume GC maintenance", broker.resume_gc_maintenance());
                }
                StartupGcMaintenance::ConfirmedJournalOnly => crate::warn_unrecorded(
                    "resume confirmed GC journal",
                    broker.resume_confirmed_gc_journal_only(),
                ),
            }
        }
        Ok(broker)
    }

    pub fn main_root(&self) -> &Path {
        &self.main_root
    }

    pub(in super::super) fn session_context(&self, mut context: SessionContext) -> SessionContext {
        if context.repository_name.is_none()
            && (context.tab_name.is_some() || context.ai_provider.is_some())
        {
            context.repository_name = self
                .main_root
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string);
        }
        context
    }
}

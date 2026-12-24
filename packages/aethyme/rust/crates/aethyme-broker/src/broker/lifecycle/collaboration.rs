//! Collaboration state and repository contracts.

use super::*;

impl Broker {
    /// The collaboration fence for this repository (#660): raise
    /// `broker.db`'s compatibility floor to [`crate::COLLABORATION_FENCE_SCHEMA`]
    /// when the **committed** config requires capture, and report it.
    ///
    /// - Only the copy committed on the fetched default branch counts. An
    ///   uncommitted or experimental `required`, or a feature branch checked
    ///   out in the main checkout, never fences: the floor is never lowered.
    /// - Once fenced, this is one meta query.
    /// - Read-only stores (`query_only`: snapshot opens, the missing-database
    ///   in-memory store, migrated temporary copies) never write; a fence the
    ///   committed config requires is reported as `pending`.
    /// - Never fails: a read or write error is warned about, and a raise that
    ///   could not be written is reported as `pending`. The next writable
    ///   status, submit or promotion retries.
    pub(crate) fn collaboration_fence_state(
        &self,
        trigger: FenceTrigger<'_>,
    ) -> Option<crate::CollaborationFence> {
        let conn = self.store.connection();
        match crate::schema::collaboration_fence(conn) {
            Ok(Some(fence)) => return Some(fence),
            Ok(None) => {}
            Err(error) => {
                crate::warn_unrecorded("read the collaboration fence", Err::<(), _>(error));
                return None;
            }
        }
        let loaded;
        let config = match trigger {
            FenceTrigger::Open | FenceTrigger::Config(None) => {
                loaded = match crate::merge::committed_repository_config_checked(&self.main_root) {
                    Ok(Some(text)) => Some((text, "committed")),
                    Ok(None) => return None,
                    Err(error) => {
                        crate::warn_unrecorded(
                            "resolve the committed configuration for the collaboration fence",
                            Err::<(), _>(error),
                        );
                        // An unresolved policy is not evidence that the
                        // repository requires capture. Keep it visible as a
                        // pending read without persisting a one-way floor;
                        // the next open must recheck repaired committed text.
                        return Some(crate::CollaborationFence::pending_unresolved_config());
                    }
                };
                loaded.as_ref()
            }
            FenceTrigger::Config(Some(config)) => Some(config),
        };
        let (text, "committed") = config.map(|(text, source)| (text.as_str(), *source))? else {
            return None;
        };
        if !crate::collaboration_submit::requires_capture(
            &crate::collaboration_submit::setting_from_text(Some(text)),
        ) {
            return None;
        }
        let read_only = conn
            .pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0))
            .unwrap_or(true);
        if read_only {
            return Some(crate::CollaborationFence::pending());
        }
        match crate::schema::raise_collaboration_fence(conn, "committed")
            .and_then(|()| crate::schema::collaboration_fence(conn))
        {
            Ok(Some(fence)) => Some(fence),
            Ok(None) => Some(crate::CollaborationFence::pending()),
            Err(error) => {
                crate::warn_unrecorded(
                    "raise the collaboration fence (the next status or submit retries)",
                    Err::<(), _>(error),
                );
                Some(crate::CollaborationFence::pending())
            }
        }
    }

    /// Open `project`'s collaboration state for this repository.
    pub(crate) fn collaboration_store(
        &self,
        project: &crate::collaboration_state::ProjectKey,
    ) -> Result<
        crate::collaboration_state::CollaborationStore,
        crate::collaboration_state::CollaborationStateError,
    > {
        if let Some(root) = self.collaboration_state_override.as_deref()
            && !root.is_absolute()
        {
            return Err(
                crate::collaboration_state::CollaborationStateError::RelativeRoot {
                    root: root.to_path_buf(),
                },
            );
        }
        let root = self
            .collaboration_state_override
            .as_deref()
            .map(crate::collaboration_state::CollaborationRoot::under_host_state)
            .or_else(|| self.storage_context.collaboration_root());
        match root {
            Some(root) => crate::collaboration_state::CollaborationStore::open(
                &root,
                project,
                &crate::collaboration_state::forbidden_roots(&self.main_root),
            ),
            None if !self.storage_context.host_state_dir_is_explicit
                && crate::host_state::path_is_ephemeral(&self.main_root) =>
            {
                Err(
                    crate::collaboration_state::CollaborationStateError::EphemeralRepository {
                        repository: self.main_root.clone(),
                    },
                )
            }
            None => crate::collaboration_state::open_for_repository(&self.main_root, project),
        }
    }

    pub(in super::super) fn capture_repository_contract(
        &self,
        checkout_root: &Path,
        backfilled: bool,
    ) -> Result<crate::RepositoryContract, BrokerOpError> {
        // Canonical deployment files travel with each worktree. Local-only
        // artifacts are intentionally untracked and belong to the clone's
        // primary checkout, so a spawned linked worktree cannot contain them.
        let contract_root = if crate::detect_repository_mode(&self.main_root)
            == crate::RepositoryDeploymentMode::LocalOnly
        {
            self.main_root.as_path()
        } else {
            checkout_root
        };
        crate::RepositoryContract::capture(contract_root, backfilled).map_err(|reason| {
            BrokerOpError::RepositoryContract {
                path: contract_root.display().to_string(),
                reason,
            }
        })
    }

    pub(in super::super) fn backfill_live_repository_contracts(
        &mut self,
    ) -> Result<(), BrokerOpError> {
        for session in self.store.sessions_missing_repository_contract()? {
            let recorded_worktree = PathBuf::from(&session.worktree_path);
            let checkout_root = if recorded_worktree.is_dir() {
                recorded_worktree.as_path()
            } else {
                self.main_root.as_path()
            };
            let contract = self.capture_repository_contract(checkout_root, true)?;
            self.store
                .backfill_session_repository_contract(session.id, &contract)?;
        }
        Ok(())
    }
}

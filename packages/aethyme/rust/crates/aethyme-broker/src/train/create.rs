//! Assembling the next train.

use super::*;

impl Broker {
    /// Assemble and publish the next configured batch of locally verified JJ
    /// sessions. All remote Git and GitHub writes use the coordinated lane.
    pub fn create_integration_train(&mut self) -> Result<IntegrationTrainReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("integration_train");
        let root = self.main_root().to_path_buf();
        if crate::vcs::VcsBackend::detect(&root).map_err(train_refused)?
            != crate::vcs::VcsBackend::JjColocated
        {
            return Err(train_refused(
                "local integration trains require [vcs].backend = 'jj' or an available colocated JJ backend",
            ));
        }
        let backend = crate::vcs::VcsBackend::JjColocated;
        backend.ensure_colocated(&root).map_err(train_refused)?;
        let _train_lock = integration_train_lock(&root)?;
        let max_size = configured_train_size(&root);
        let preliminary = self
            .store_ref()
            .verified_train_candidates(max_size)
            .map_err(BrokerOpError::from)?;
        let Some(first) = preliminary.first() else {
            return Err(train_refused(
                "no live, current JJ sessions are eligible for a new train; if a prior publication may have sent a branch, inspect broker advanced operations list before retrying",
            ));
        };
        let default = tracked_default(self.repo_handle()).ok_or_else(|| {
            train_refused("the repository has no configured remote default branch")
        })?;
        let target = self
            .repo_handle()
            .resolve_remote_target(&default.remote, None)
            .map_err(|error| train_refused(error.to_string()))?;
        self.fetch_default_branch(first.session_id, &default, Some(&target), &root)
            .map_err(train_refused)?;
        crate::vcs::run_jj_in_canonical_checkout(&root, &["git", "import"])
            .map_err(train_refused)?;
        let default = tracked_default(self.repo_handle())
            .ok_or_else(|| train_refused("the repository has no fetched remote default branch"))?;
        if !crate::session_push::push_authorized(self.repo_handle(), &default)
            .map_err(|error| train_refused(error.to_string()))?
        {
            return Err(train_refused(format!(
                "repository policy delivery.push_session_branches is not enabled on {} ({})",
                default.tracking_ref,
                &default.commit[..default.commit.len().min(12)],
            )));
        }
        let base_target_sha = self
            .repo_handle()
            .resolve_ref(&default.tracking_ref)
            .ok_or_else(|| {
                train_refused(format!(
                    "{} did not resolve after fetch",
                    default.tracking_ref
                ))
            })?;

        let mut candidates = preliminary
            .into_iter()
            .filter(|candidate| {
                let worktree = Path::new(&candidate.worktree_path);
                !worktree
                    .join(".aethyme/broker-action-required.md")
                    .is_file()
                    && GitRepo::discover(worktree)
                        .and_then(|repo| repo.head_commit())
                        .is_ok_and(|head| head == candidate.verified_head)
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err(train_refused(
                "all Verified queue entries changed after verification; run broker submit again",
            ));
        }
        for candidate in &candidates {
            let worktree = Path::new(&candidate.worktree_path);
            let snapshot_diff = crate::vcs::run_jj(
                worktree,
                &[
                    "diff",
                    "--from",
                    candidate.verified_head.as_str(),
                    "--to",
                    "@",
                    "--summary",
                ],
            )
            .map_err(train_refused)?;
            if !snapshot_diff.trim().is_empty() {
                return Err(train_refused(format!(
                    "session {} has JJ auto-snapshotted changes after its Verified head {}; run broker submit again before assembling a train",
                    candidate.session_id, candidate.verified_head
                )));
            }
        }
        // A session's stored change ID may predate commits created after
        // workspace provisioning. Attribute conflicts against the exact
        // verified commit that the train will assemble, not that stale ID.
        for candidate in &mut candidates {
            let worktree = Path::new(&candidate.worktree_path);
            let change_id = crate::vcs::run_jj_as_recorded(
                worktree,
                &[
                    "log",
                    "-r",
                    candidate.verified_head.as_str(),
                    "--no-graph",
                    "-T",
                    "change_id",
                ],
            )
            .map_err(train_refused)?;
            if change_id.trim().is_empty() {
                return Err(train_refused(format!(
                    "JJ returned no change ID for verified session {} head {}",
                    candidate.session_id, candidate.verified_head
                )));
            }
            candidate.jj_change_id = change_id.trim().to_owned();
        }

        let train_id = new_train_id();
        let branch = format!("agent/{train_id}");
        let gate_run_id = format!("{train_id}:gates");
        let train_root = root.join(".aethyme/trains");
        std::fs::create_dir_all(&train_root).map_err(|error| train_refused(error.to_string()))?;
        let workspace_path = train_root.join(&train_id);
        let workspace_name = format!("aethyme-{train_id}");
        if workspace_path.exists() {
            return Err(train_refused(format!(
                "train workspace {} already exists",
                workspace_path.display()
            )));
        }
        let workspace_started = Instant::now();
        backend
            .add_workspace(&root, &workspace_name, &workspace_path, &base_target_sha)
            .map_err(train_refused)?;
        let mut workspace_event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::WorkspaceCreate,
            crate::audit::BrokerOutcome::Ok,
            0,
        );
        workspace_event.trace_id = Some(format!("train:{train_id}"));
        workspace_event.train_id = Some(train_id.clone());
        workspace_event.base_target_sha = Some(base_target_sha.clone());
        workspace_event.metadata = serde_json::json!({
            "workspace_name": &workspace_name,
            "workspace_kind": "integration_train",
            "backend": "jj_colocated",
        });
        workspace_event.duration_ms = elapsed_ms(workspace_started);
        crate::warn_unrecorded(
            "record train workspace creation",
            self.store().record_broker_event(&root, workspace_event),
        );

        let result = self.assemble_and_publish_train(
            &root,
            &workspace_path,
            &workspace_name,
            &train_id,
            &branch,
            &gate_run_id,
            &base_target_sha,
            &default,
            &target,
            candidates,
        );
        if let Err(error) = self.repo_handle().worktree_remove_registered_with_jj_name(
            &workspace_path,
            true,
            Some(&workspace_name),
        ) {
            crate::warn_unrecorded("remove train JJ workspace", Err::<(), _>(error));
        }
        result
    }
}

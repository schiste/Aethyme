//! Local, JJ-backed integration trains and their publication audit trail.

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::operations::{CoordinatedCommand, QueueWait};
use crate::session_push::tracked_default;
use crate::{Broker, BrokerOpError, GitRepo, OperationEffect, OperationProvider};

static NEXT_TRAIN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, serde::Serialize)]
pub struct IntegrationTrainReport {
    pub train_id: String,
    pub session_ids: Vec<i64>,
    pub base_target_sha: String,
    pub head_commit_sha: String,
    pub branch: String,
    pub gate_run_id: String,
    pub gate_outcomes: Vec<crate::gates::GateRunOutcome>,
    pub pr_url: String,
    pub pr_number: Option<i64>,
}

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

    #[allow(clippy::too_many_arguments)]
    fn assemble_and_publish_train(
        &mut self,
        root: &Path,
        workspace: &Path,
        _workspace_name: &str,
        train_id: &str,
        branch: &str,
        gate_run_id: &str,
        base_sha: &str,
        default: &crate::session_push::TrackedDefault,
        target: &crate::ResolvedRemoteTarget,
        mut candidates: Vec<crate::store::VerifiedTrainSession>,
    ) -> Result<IntegrationTrainReport, BrokerOpError> {
        let started = Instant::now();
        let mut ejected = Vec::new();
        let (final_gates, final_head) = loop {
            if candidates.is_empty() {
                return Err(train_refused(
                    "every candidate session was ejected during conflict or gate bisection",
                ));
            }
            set_train_revision(workspace, base_sha, &candidates).map_err(train_refused)?;
            let conflicts = conflict_change_ids(workspace).map_err(train_refused)?;
            if !conflicts.is_empty() {
                let bisection_started = Instant::now();
                // Moving to a subset can abandon the original conflicted
                // revision. Read its paths before changing the workspace.
                let files = conflict_files(workspace, &conflicts).map_err(train_refused)?;
                let (culprit, files) = isolate_train_failure(&candidates, files, |subset| {
                    set_train_revision(workspace, base_sha, subset).map_err(train_refused)?;
                    let conflicts = conflict_change_ids(workspace).map_err(train_refused)?;
                    if conflicts.is_empty() {
                        return Ok(None);
                    }
                    conflict_files(workspace, &conflicts)
                        .map(Some)
                        .map_err(train_refused)
                })?;
                self.record_train_bisection(
                    root,
                    train_id,
                    base_sha,
                    &candidates[culprit],
                    &files,
                    "jj_conflict",
                    elapsed_ms(bisection_started),
                );
                ejected.push(candidates.remove(culprit));
                continue;
            }

            let session_ids = candidates
                .iter()
                .map(|candidate| candidate.session_id)
                .collect::<Vec<_>>();
            let message = format!(
                "Aethyme integration train {train_id}\n\nAethyme-Train-Id: {train_id}\nAethyme-Session-Ids: {}",
                session_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            jj_output(workspace, &["describe", "-r", "@", "-m", message.as_str()])
                .map_err(train_refused)?;
            let gate_head = materialize_gate_head(workspace)?;
            let gate_started = Instant::now();
            let outcomes = match self.run_train_gates(workspace) {
                Ok(outcomes) => outcomes,
                Err(error) => {
                    self.record_train_gate_error(
                        root,
                        train_id,
                        gate_run_id,
                        base_sha,
                        gate_head.trim(),
                        &candidates,
                        false,
                        elapsed_ms(gate_started),
                        &error,
                    );
                    return Err(error);
                }
            };
            self.record_train_gate_events(
                root,
                train_id,
                gate_run_id,
                base_sha,
                gate_head.trim(),
                &candidates,
                &outcomes,
                false,
            );
            match train_gate_decision(&outcomes) {
                TrainGateDecision::Incomplete => {
                    let gates = incomplete_gate_names(&outcomes);
                    return Err(train_refused(format!(
                        "candidate gates did not produce a verdict ({gates}); no session was ejected"
                    )));
                }
                TrainGateDecision::Pass => {}
                TrainGateDecision::Fail => {
                    let bisection_started = Instant::now();
                    let culprit = self.find_gate_failure_culprit(
                        root,
                        workspace,
                        train_id,
                        gate_run_id,
                        base_sha,
                        &candidates,
                    )?;
                    let files =
                        changed_paths(workspace, base_sha, &candidates[culprit].verified_head);
                    self.record_train_bisection(
                        root,
                        train_id,
                        base_sha,
                        &candidates[culprit],
                        &files,
                        "gate_failure",
                        elapsed_ms(bisection_started),
                    );
                    ejected.push(candidates.remove(culprit));
                    continue;
                }
            }
            let mut assembled = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::TrainAssemble,
                crate::audit::BrokerOutcome::Ok,
                elapsed_ms(started),
            );
            assembled.train_id = Some(train_id.to_owned());
            assembled.trace_id = Some(format!("train:{train_id}"));
            assembled.base_target_sha = Some(base_sha.to_owned());
            assembled.head_commit_sha = Some(gate_head.clone());
            assembled.metadata = serde_json::json!({
                "batch_size": candidates.len(),
                "session_ids": candidates.iter().map(|candidate| candidate.session_id).collect::<Vec<_>>(),
                "ejected_session_ids": ejected.iter().map(|candidate| candidate.session_id).collect::<Vec<_>>(),
                "gate_run_id": gate_run_id,
                "gate_duration_ms": elapsed_ms(gate_started),
            });
            crate::warn_unrecorded(
                "record train assembly",
                self.store().record_broker_event(root, assembled),
            );
            for candidate in &candidates {
                let mut event = crate::audit::NewBrokerEvent::new(
                    crate::audit::BrokerStage::TrainAssemble,
                    crate::audit::BrokerOutcome::Ok,
                    elapsed_ms(started),
                );
                event.session_id = Some(candidate.session_id);
                event.trace_id = Some(candidate.trace_id.clone());
                event.train_id = Some(train_id.to_owned());
                event.jj_change_id = Some(candidate.jj_change_id.clone());
                event.base_target_sha = Some(base_sha.to_owned());
                event.head_commit_sha = Some(gate_head.clone());
                event.metadata = serde_json::json!({
                    "batch_size": candidates.len(),
                    "session_ids": candidates.iter().map(|item| item.session_id).collect::<Vec<_>>(),
                    "gate_run_id": gate_run_id,
                });
                // Keep the membership durable before the remote write. A
                // subsequent train consults it and the exact push journal
                // if this command cannot record the PR publication.
                self.store().record_broker_event(root, event)?;
            }
            break (outcomes, gate_head);
        };

        let session_ids = candidates
            .iter()
            .map(|candidate| candidate.session_id)
            .collect::<Vec<_>>();
        if GitRepo::discover(root)
            .ok()
            .and_then(|repo| repo.resolve_ref(&format!("refs/heads/{branch}")))
            .is_some()
        {
            return Err(train_refused(format!(
                "train branch {branch} already exists; refusing to replace it"
            )));
        }

        let push_started = Instant::now();
        let session_id = candidates[0].session_id;
        let publication = (|| -> Result<(String, Option<i64>), BrokerOpError> {
            if GitRepo::discover(root)
                .ok()
                .and_then(|repo| repo.resolve_ref(&format!("refs/heads/{branch}")))
                .is_none()
            {
                // In colocated mode this coordinated Git branch is also the
                // JJ bookmark. Creating it through the operation lane keeps
                // shared local refs auditable across workspaces.
                self.run_train_git_operation(
                    session_id,
                    workspace,
                    vec!["branch".into(), branch.to_owned(), final_head.clone()],
                    OperationEffect::Write,
                    format!("materialize local integration train {train_id}"),
                    format!("train:{train_id}:bookmark"),
                    None,
                )?;
            }
            // The coordinated Git branch creation is imported as the
            // same-named JJ bookmark in a colocated workspace. Verify that
            // it points at the gated train revision before publishing it.
            crate::vcs::run_jj(workspace, &["git", "import"]).map_err(train_refused)?;
            let operation = jj_output(
                workspace,
                &["op", "log", "--limit", "1", "--no-graph", "-T", "id"],
            )
            .map_err(train_refused)?;
            let bookmark_head = jj_output(
                workspace,
                &[
                    "--at-operation",
                    &operation,
                    "log",
                    "-r",
                    branch,
                    "--no-graph",
                    "-T",
                    "commit_id",
                ],
            )
            .map_err(train_refused)?;
            if bookmark_head.trim() != final_head {
                return Err(train_refused(format!(
                    "JJ bookmark {branch} resolves to {}, expected gated train head {final_head}",
                    bookmark_head.trim()
                )));
            }
            let push = self.run_coordinated_jj_bookmark_push(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Git,
                    repository: None,
                    resolved_target: Some(target.clone()),
                    scope: Some(format!("train:{train_id}:push")),
                    declared_effect: Some(OperationEffect::Write),
                    destructive_confirmed: false,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: Some(format!(
                        "publish verified integration train {train_id}"
                    )),
                    args: vec![
                        "push".into(),
                        "--porcelain".into(),
                        "--no-follow-tags".into(),
                        default.remote.clone(),
                        format!("{final_head}:refs/heads/{branch}"),
                    ],
                },
                workspace,
                &operation,
                branch,
                &final_head,
                (&format!("refs/heads/{}", default.branch), base_sha),
            )?;
            if !push.ok() {
                return Err(train_refused(format!(
                    "coordinated JJ train push failed: {}",
                    push.stderr.trim()
                )));
            }

            let trace_ids = candidates
                .iter()
                .map(|candidate| candidate.trace_id.clone())
                .collect::<Vec<_>>();
            let audit = serde_json::json!({
                "train_id": train_id,
                "sessions": &session_ids,
                "base_target_sha": base_sha,
                "gate_run_id": gate_run_id,
                "trace_ids": trace_ids,
            });
            let body = format!(
                "This pull request contains a locally assembled Aethyme integration train.\n\n<!-- aethyme-audit:v1 {} -->",
                serde_json::to_string(&audit).map_err(|error| train_refused(error.to_string()))?
            );
            let repository = target.display_slug.clone();
            let create = self.run_coordinated_operation_at_with_wait(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Github,
                    repository: Some(repository.clone()),
                    resolved_target: None,
                    scope: Some(format!("train:{train_id}:pr-create")),
                    declared_effect: Some(OperationEffect::Write),
                    destructive_confirmed: false,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: Some(format!(
                        "open verified integration train {train_id}"
                    )),
                    args: vec![
                        "pr".into(),
                        "create".into(),
                        "--draft".into(),
                        "--head".into(),
                        branch.to_owned(),
                        "--base".into(),
                        default.branch.clone(),
                        "--title".into(),
                        format!("Aethyme integration train {train_id}"),
                        "--body".into(),
                        body,
                    ],
                },
                workspace,
                QueueWait::Seconds(60),
            )?;
            if !create.ok() {
                return Err(train_refused(format!(
                    "train branch {branch} was pushed, but PR operation {} is {}: {}",
                    create.operation.id,
                    create.operation.status.as_str(),
                    create.stderr.trim()
                )));
            }
            let pr = self
                .find_session_pull_request(session_id, &repository, branch, workspace)?
                .ok_or_else(|| {
                    train_refused(format!(
                        "train branch {branch} was pushed, but GitHub lists no open PR after operation {}; inspect the operation before retrying",
                        create.operation.id
                    ))
                })?;
            Ok((pr.url, Some(pr.number)))
        })();
        let push_duration = elapsed_ms(push_started);
        let (pr_url, pr_number) = match publication {
            Ok(publication) => publication,
            Err(error) => {
                self.record_train_pr_push_events(
                    root,
                    train_id,
                    branch,
                    base_sha,
                    &final_head,
                    gate_run_id,
                    &session_ids,
                    &candidates,
                    crate::audit::BrokerOutcome::Error,
                    push_duration,
                    None,
                    None,
                );
                return Err(error);
            }
        };
        self.record_train_pr_push_events(
            root,
            train_id,
            branch,
            base_sha,
            &final_head,
            gate_run_id,
            &session_ids,
            &candidates,
            crate::audit::BrokerOutcome::Ok,
            push_duration,
            Some(&pr_url),
            pr_number,
        );
        Ok(IntegrationTrainReport {
            train_id: train_id.to_owned(),
            session_ids,
            base_target_sha: base_sha.to_owned(),
            head_commit_sha: final_head,
            branch: branch.to_owned(),
            gate_run_id: gate_run_id.to_owned(),
            gate_outcomes: final_gates,
            pr_url,
            pr_number,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_train_pr_push_events(
        &mut self,
        root: &Path,
        train_id: &str,
        branch: &str,
        base_sha: &str,
        head_sha: &str,
        gate_run_id: &str,
        session_ids: &[i64],
        candidates: &[crate::store::VerifiedTrainSession],
        outcome: crate::audit::BrokerOutcome,
        duration_ms: i64,
        pr_url: Option<&str>,
        pr_number: Option<i64>,
    ) {
        let metadata = serde_json::json!({
            "branch": branch,
            "transport": "jj",
            "pr_number": pr_number,
            "pr_url": pr_url,
            "session_ids": session_ids,
            "batch_size": candidates.len(),
            "gate_run_id": gate_run_id,
            "bookmark": branch,
            "push_transport": "jj",
        });
        let mut train_event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::PrPush,
            outcome,
            duration_ms,
        );
        train_event.trace_id = Some(format!("train:{train_id}"));
        train_event.train_id = Some(train_id.to_owned());
        train_event.base_target_sha = Some(base_sha.to_owned());
        train_event.head_commit_sha = Some(head_sha.to_owned());
        train_event.metadata = metadata.clone();
        crate::warn_unrecorded(
            "record train pull request publication",
            self.store().record_broker_event(root, train_event),
        );
        for candidate in candidates {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::PrPush,
                outcome,
                duration_ms,
            );
            event.session_id = Some(candidate.session_id);
            event.trace_id = Some(candidate.trace_id.clone());
            event.train_id = Some(train_id.to_owned());
            event.jj_change_id = Some(candidate.jj_change_id.clone());
            event.base_target_sha = Some(base_sha.to_owned());
            event.head_commit_sha = Some(head_sha.to_owned());
            event.metadata = metadata.clone();
            crate::warn_unrecorded(
                "record session train pull request publication",
                self.store().record_broker_event(root, event),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_train_gate_events(
        &mut self,
        root: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        head_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
        outcomes: &[crate::gates::GateRunOutcome],
        bisection: bool,
    ) {
        for outcome in outcomes {
            let event_outcome = match outcome.status.as_str() {
                "pass" => crate::audit::BrokerOutcome::Ok,
                "fail" => crate::audit::BrokerOutcome::GateFailed,
                _ => crate::audit::BrokerOutcome::Error,
            };
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::GateRun,
                event_outcome,
                outcome.duration_ms.unwrap_or_default(),
            );
            event.trace_id = Some(format!("train:{train_id}"));
            event.train_id = Some(train_id.to_owned());
            event.base_target_sha = Some(base_sha.to_owned());
            event.head_commit_sha = Some(head_sha.to_owned());
            event.metadata = serde_json::json!({
                "gate_run_id": gate_run_id,
                "gate": outcome.gate,
                "status": outcome.status.as_str(),
                "cached": outcome.cached,
                "bisection": bisection,
                "session_ids": candidates.iter().map(|item| item.session_id).collect::<Vec<_>>(),
                "trace_ids": candidates.iter().map(|item| item.trace_id.as_str()).collect::<Vec<_>>(),
            });
            crate::warn_unrecorded(
                "record train gate telemetry",
                self.store().record_broker_event(root, event),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_train_gate_error(
        &mut self,
        root: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        head_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
        bisection: bool,
        duration_ms: i64,
        error: &BrokerOpError,
    ) {
        let mut event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::GateRun,
            crate::audit::BrokerOutcome::Error,
            duration_ms,
        );
        event.trace_id = Some(format!("train:{train_id}"));
        event.train_id = Some(train_id.to_owned());
        event.base_target_sha = Some(base_sha.to_owned());
        event.head_commit_sha = Some(head_sha.to_owned());
        event.metadata = serde_json::json!({
            "gate_run_id": gate_run_id,
            "status": "error",
            "error": error.to_string(),
            "bisection": bisection,
            "session_ids": candidates.iter().map(|item| item.session_id).collect::<Vec<_>>(),
            "trace_ids": candidates.iter().map(|item| item.trace_id.as_str()).collect::<Vec<_>>(),
        });
        crate::warn_unrecorded(
            "record failed train gate telemetry",
            self.store().record_broker_event(root, event),
        );
    }

    fn run_train_gates(
        &mut self,
        workspace: &Path,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        match self.run_all_gates(workspace) {
            // Like ordinary submit, an undeclared gate policy selects no
            // checks. Invalid or untrusted policies must still refuse.
            Err(BrokerOpError::GateConfig(crate::gates::GateConfigError::Missing(_))) => {
                Ok(Vec::new())
            }
            result => result,
        }
    }

    fn find_gate_failure_culprit(
        &mut self,
        root: &Path,
        workspace: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
    ) -> Result<usize, BrokerOpError> {
        let mut probe = |subset: &[crate::store::VerifiedTrainSession]| {
            set_train_revision(workspace, base_sha, subset).map_err(train_refused)?;
            if !conflict_change_ids(workspace)
                .map_err(train_refused)?
                .is_empty()
            {
                return Err(train_refused(
                    "train gate bisection encountered an unresolved conflict",
                ));
            }
            let gate_head = materialize_gate_head(workspace)?;
            let gate_started = Instant::now();
            let outcomes = match self.run_train_gates(workspace) {
                Ok(outcomes) => outcomes,
                Err(error) => {
                    self.record_train_gate_error(
                        root,
                        train_id,
                        gate_run_id,
                        base_sha,
                        gate_head.trim(),
                        subset,
                        true,
                        elapsed_ms(gate_started),
                        &error,
                    );
                    return Err(error);
                }
            };
            self.record_train_gate_events(
                root,
                train_id,
                gate_run_id,
                base_sha,
                gate_head.trim(),
                subset,
                &outcomes,
                true,
            );
            match train_gate_decision(&outcomes) {
                TrainGateDecision::Incomplete => {
                    let gates = incomplete_gate_names(&outcomes);
                    Err(train_refused(format!(
                        "train bisection gates did not produce a verdict ({gates}); no session was ejected"
                    )))
                }
                TrainGateDecision::Fail => Ok(Some(())),
                TrainGateDecision::Pass => Ok(None),
            }
        };
        // A failing baseline is not evidence against any session. An empty
        // subset has exactly the default branch's tree and gate definitions.
        if probe(&[])?.is_some() {
            return Err(train_refused(format!(
                "candidate gates also failed on the default branch tree at {base_sha}; no session was ejected"
            )));
        }
        let (culprit, ()) = isolate_train_failure(candidates, (), probe)?;
        Ok(culprit)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_train_bisection(
        &mut self,
        root: &Path,
        train_id: &str,
        base_sha: &str,
        culprit: &crate::store::VerifiedTrainSession,
        files: &[String],
        reason: &str,
        duration_ms: i64,
    ) {
        let mut event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::TrainBisect,
            crate::audit::BrokerOutcome::Bisected,
            duration_ms,
        );
        event.session_id = Some(culprit.session_id);
        event.trace_id = Some(culprit.trace_id.clone());
        event.train_id = Some(train_id.to_owned());
        event.jj_change_id = Some(culprit.jj_change_id.clone());
        event.base_target_sha = Some(base_sha.to_owned());
        event.head_commit_sha = Some(culprit.verified_head.clone());
        event.files_touched_count = i64::try_from(files.len()).unwrap_or(i64::MAX);
        event.conflicted_files = files.to_vec();
        event.metadata = serde_json::json!({
            "culprit_session_id": culprit.session_id,
            "reason": reason,
            "rebase_count": self.store_ref().session_vcs_counts(culprit.session_id).map(|counts| counts.0).unwrap_or_default(),
            "ejected": true,
        });
        crate::warn_unrecorded(
            "record train bisection attribution",
            self.store().record_broker_event(root, event),
        );
        write_train_action_required(culprit, train_id, reason, files);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_train_git_operation(
        &mut self,
        session_id: i64,
        cwd: &Path,
        args: Vec<String>,
        effect: OperationEffect,
        reason: String,
        scope: String,
        target: Option<crate::ResolvedRemoteTarget>,
    ) -> Result<(), BrokerOpError> {
        let report = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id,
                provider: OperationProvider::Git,
                repository: None,
                resolved_target: target,
                scope: Some(scope),
                declared_effect: Some(effect),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(reason),
                args,
            },
            cwd,
            QueueWait::Seconds(60),
        )?;
        if report.command_success {
            Ok(())
        } else {
            Err(train_refused(format!(
                "coordinated train Git operation failed: {}",
                report.stderr.trim()
            )))
        }
    }
}

fn set_train_revision(
    workspace: &Path,
    base_sha: &str,
    candidates: &[crate::store::VerifiedTrainSession],
) -> Result<(), String> {
    let mut args = vec!["new".to_owned(), base_sha.to_owned()];
    args.extend(
        candidates
            .iter()
            .map(|candidate| candidate.verified_head.clone()),
    );
    let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    jj_output(workspace, &refs).map(|_| ())
}

fn materialize_gate_head(workspace: &Path) -> Result<String, BrokerOpError> {
    let head = jj_output(
        workspace,
        &["log", "-r", "@", "--no-graph", "-T", "commit_id"],
    )
    .map_err(train_refused)?;
    // Colocation normally sets Git HEAD to the first parent of @. Gates
    // use Git commands too, so both HEAD and the files must be the train.
    GitRepo::discover(workspace)?.switch_detached(&head)?;
    Ok(head)
}

fn conflict_change_ids(workspace: &Path) -> Result<Vec<String>, String> {
    // Resolved conflicts can remain in ancestors; only the assembled `@`
    // tree determines whether this train still needs conflict ejection.
    let output = jj_output(
        workspace,
        &[
            "log",
            "-r",
            "conflicts() & @",
            "--no-graph",
            "-T",
            "change_id ++ \"\\n\"",
        ],
    )?;
    let mut ids = output
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

fn conflict_files(workspace: &Path, change_ids: &[String]) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for change_id in change_ids {
        // `jj resolve --list` is a human table whose descriptions follow each
        // path, so parsing its last token loses the actual conflict path. JJ's
        // commit template exposes the same conflict paths as serializable data.
        let output = jj_output(
            workspace,
            &[
                "log",
                "-r",
                change_id,
                "--no-graph",
                "-T",
                "json(self.conflicted_files().map(|file| file.path()))",
            ],
        )?;
        let mut revision_files = crate::vcs::parse_conflicted_file_paths_json(&output)?;
        files.append(&mut revision_files);
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn changed_paths(workspace: &Path, base: &str, head: &str) -> Vec<String> {
    GitRepo::discover(workspace)
        .and_then(|repo| repo.changed_between(base, head))
        .unwrap_or_default()
}

fn jj_output(workspace: &Path, args: &[&str]) -> Result<String, String> {
    crate::vcs::run_jj(workspace, args)
}

fn write_train_action_required(
    candidate: &crate::store::VerifiedTrainSession,
    train_id: &str,
    reason: &str,
    files: &[String],
) {
    let directory = Path::new(&candidate.worktree_path).join(".aethyme");
    let write = (|| -> Result<(), std::io::Error> {
        std::fs::create_dir_all(&directory)?;
        let payload = serde_json::json!({
            "schema": "aethyme.broker.action-required/v1",
            "kind": "train_ejection",
            "train_id": train_id,
            "session_id": candidate.session_id,
            "jj_change_id": candidate.jj_change_id,
            "reason": reason,
            "conflicted_files": files,
            "next_command": format!("aethyme broker sync --session {}", candidate.session_id),
        });
        std::fs::write(
            directory.join("broker-action-required.md"),
            format!(
                "# Broker action required\n\nThis session was ejected from integration train {train_id}.\n\n```json\n{}\n```\n",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
            ),
        )
    })();
    crate::warn_unrecorded("write train action-required notice", write);
}

fn configured_train_size(root: &Path) -> usize {
    crate::config_source::read_config_toml(&root.join(".aethyme"), "config")
        .ok()
        .flatten()
        .and_then(|(_, text)| text.parse::<toml::Value>().ok())
        .and_then(|value| value.get("train")?.get("max_size")?.as_integer())
        .and_then(|size| usize::try_from(size).ok())
        .filter(|size| *size > 0)
        .unwrap_or(8)
}

fn integration_train_lock(root: &Path) -> Result<File, BrokerOpError> {
    let run_dir = root.join(".aethyme/run");
    std::fs::create_dir_all(&run_dir).map_err(|error| train_refused(error.to_string()))?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(run_dir.join("integration-train.lock"))
        .map_err(|error| train_refused(error.to_string()))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err(train_refused(
            "another integration train is already being assembled; retry after it completes",
        )),
        Err(std::fs::TryLockError::Error(error)) => Err(train_refused(error.to_string())),
    }
}

fn new_train_id() -> String {
    let timestamp = crate::audit::format_utc_ms(crate::audit::utc_now_ms());
    let date = timestamp.get(..10).unwrap_or("1970-01-01").replace('-', "");
    let time = timestamp.get(11..19).unwrap_or("00:00:00").replace(':', "");
    let nonce = NEXT_TRAIN_ID.fetch_add(1, Ordering::Relaxed);
    let entropy = (crate::audit::utc_now_ms() as u64)
        ^ (u64::from(std::process::id()) << 19)
        ^ nonce.wrapping_mul(0x9e37_79b9);
    format!("train-{date}-{time}-{:08x}", entropy & 0xffff_ffff)
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrainGateDecision {
    Pass,
    Fail,
    Incomplete,
}

fn train_gate_is_incomplete(outcome: &crate::gates::GateRunOutcome) -> bool {
    outcome.is_host_fault()
        || !matches!(
            outcome.status,
            crate::GateStatus::Pass | crate::GateStatus::Fail
        )
}

fn train_gate_decision(outcomes: &[crate::gates::GateRunOutcome]) -> TrainGateDecision {
    if outcomes.iter().any(train_gate_is_incomplete) {
        TrainGateDecision::Incomplete
    } else if outcomes
        .iter()
        .any(|outcome| outcome.status.as_str() == "fail")
    {
        TrainGateDecision::Fail
    } else {
        TrainGateDecision::Pass
    }
}

fn incomplete_gate_names(outcomes: &[crate::gates::GateRunOutcome]) -> String {
    outcomes
        .iter()
        .filter(|outcome| train_gate_is_incomplete(outcome))
        .map(|outcome| format!("{} ({})", outcome.gate, outcome.status.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Narrow a known failure to a subset where removing any individual
/// session makes the observed failure disappear. A cross-half interaction
/// requires probing deletions, since neither half alone reproduces it.
fn isolate_train_failure<T>(
    candidates: &[crate::store::VerifiedTrainSession],
    mut failure: T,
    mut probe: impl FnMut(&[crate::store::VerifiedTrainSession]) -> Result<Option<T>, BrokerOpError>,
) -> Result<(usize, T), BrokerOpError> {
    let _span = crate::phase_telemetry::span("train_bisect");
    let mut subset = candidates.to_vec();
    'minimize: while subset.len() > 1 {
        let midpoint = subset.len().div_ceil(2);
        if let Some(result) = probe(&subset[..midpoint])? {
            subset.truncate(midpoint);
            failure = result;
            continue;
        }
        if let Some(result) = probe(&subset[midpoint..])? {
            subset = subset.split_off(midpoint);
            failure = result;
            continue;
        }
        // At size two the two halves already cover every single deletion.
        if subset.len() > 2 {
            for index in (0..subset.len()).rev() {
                let mut reduced = subset.clone();
                reduced.remove(index);
                if let Some(result) = probe(&reduced)? {
                    subset = reduced;
                    failure = result;
                    continue 'minimize;
                }
            }
        }
        break;
    }

    let culprit = subset
        .last()
        .and_then(|last| {
            candidates
                .iter()
                .position(|item| item.session_id == last.session_id)
        })
        .ok_or_else(|| train_refused("train bisection lost its candidate session"))?;
    Ok((culprit, failure))
}

fn train_refused(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::SessionPushRefused {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(status: crate::GateStatus) -> crate::gates::GateRunOutcome {
        crate::gates::GateRunOutcome {
            gate: "test".into(),
            run_id: None,
            tree_hash: String::new(),
            definition_hash: String::new(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            status,
            failure_class: None,
            cached: false,
            exit_code: None,
            duration_ms: Some(1),
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        }
    }

    fn candidate(session_id: i64) -> crate::store::VerifiedTrainSession {
        crate::store::VerifiedTrainSession {
            session_id,
            worktree_path: format!("/worktree/{session_id}"),
            jj_change_id: format!("change-{session_id}"),
            trace_id: format!("trace-{session_id}"),
            verified_head: format!("head-{session_id}"),
        }
    }

    #[test]
    fn train_bisection_only_attributes_completed_gate_failures() {
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Pass)]),
            TrainGateDecision::Pass
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Fail)]),
            TrainGateDecision::Fail
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Error)]),
            TrainGateDecision::Incomplete
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Cancelled)]),
            TrainGateDecision::Incomplete
        );
        let mut fault = gate(crate::GateStatus::Fail);
        fault.host_fault = true;
        assert_eq!(train_gate_decision(&[fault]), TrainGateDecision::Incomplete);
    }

    #[test]
    fn interaction_bisection_preserves_unrelated_sessions_on_both_halves() {
        let candidates = (1..=8).map(candidate).collect::<Vec<_>>();
        let reproduces = |subset: &[crate::store::VerifiedTrainSession]| {
            let ids = subset
                .iter()
                .map(|item| item.session_id)
                .collect::<Vec<_>>();
            Ok((ids.contains(&2) && ids.contains(&5)).then_some(ids))
        };
        let (index, minimal) =
            isolate_train_failure(&candidates, (1..=8).collect(), reproduces).unwrap();
        assert_eq!(candidates[index].session_id, 5);
        assert_eq!(minimal, [2, 5]);
    }

    #[test]
    fn integration_train_lock_excludes_concurrent_assembly() {
        let repository = tempfile::tempdir().unwrap();
        let lock = integration_train_lock(repository.path()).unwrap();
        assert!(integration_train_lock(repository.path()).is_err());
        drop(lock);
        assert!(integration_train_lock(repository.path()).is_ok());
    }
}

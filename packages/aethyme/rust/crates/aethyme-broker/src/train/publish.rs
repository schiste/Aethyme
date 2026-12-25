//! Assembling and publishing one train.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_and_publish_train(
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
}

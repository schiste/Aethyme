//! Building the first-enrollment plan.

use super::*;

/// The integration ref's commit, when it still plays a part in this
/// repository; `None` otherwise.
///
/// Sessions are cut from, and `submit` verifies against, the fetched default
/// branch whenever there is one, and enrollment neither creates nor moves
/// integration. With a fetched default branch the plan therefore does not
/// read integration at all: leftover commits there cannot be lost, need no
/// preservation ref, and do not block enrollment. Without one, `submit` still
/// falls back to integration, so the plan reads, preserves and checks it as
/// before. The same resolution as `Broker::submission_base`.
fn integration_ref_in_play(
    repo: &aethyme_broker::GitRepo,
    integration_ref: &str,
) -> Option<String> {
    if repo.upstream_default().is_some() {
        return None;
    }
    repo.resolve_ref(integration_ref)
}

pub fn build_plan(repo_hint: &Path) -> Result<FirstEnrollmentPlan, String> {
    build_plan_with_diff(repo_hint).map(|(plan, _)| plan)
}

pub(super) fn build_plan_with_diff(
    repo_hint: &Path,
) -> Result<(FirstEnrollmentPlan, String), String> {
    let repo = aethyme_broker::GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let main_root = repo.main_root().map_err(|error| error.to_string())?;
    let remote = "origin";
    let remote_default = repo
        .remote_default_branch(remote)
        .map_err(|error| format!("inspect origin default branch: {error}"))?;
    let default_name = remote_default
        .ref_name
        .strip_prefix("refs/heads/")
        .ok_or_else(|| "origin default branch is not under refs/heads".to_string())?;
    let local_default_ref = format!("refs/heads/{default_name}");
    let integration_branch = aethyme_broker::PromoteConfig::load(&main_root).branch;
    let integration_ref = format!("refs/heads/{integration_branch}");
    let local_default_sha = repo.resolve_ref(&local_default_ref);
    let integration_sha = integration_ref_in_play(&repo, &integration_ref);

    let disposable = DisposableRemoteTree::new(&main_root, remote, &remote_default)?;
    let (generated_tree, generated_diff) =
        crate::repository_upgrade::initial_enrollment_plan_with_diff(&disposable.root, None)?;
    let planned_paths = generated_tree.planned_paths.clone();
    let generated_changes = generated_tree.changes.clone();
    let dirty_paths = repo.dirty_paths().map_err(|error| error.to_string())?;
    let (overlapping_dirty_paths, disjoint_dirty_paths): (Vec<_>, Vec<_>) =
        dirty_paths.iter().cloned().partition(|dirty| {
            planned_paths
                .iter()
                .any(|planned| paths_overlap(dirty, planned))
        });
    let (live_session_ids, nonterminal_queue_entry_ids) = broker_preconditions(&main_root)?;
    let hook_manager = hook_manager_state(&repo)?;
    let (shared_activation_present, shared_activation_sha256) = activation_state(&repo)?;
    let (local_exclude_before_sha256, local_exclude_after_sha256, local_exclude_update_required) =
        local_exclude_state(&repo)?;
    let (local_ahead_upstream_commits, local_behind_upstream_commits) =
        disposable.relation(local_default_sha.as_deref(), &remote_default.sha)?;

    let integration_can_rebase_to_upstream = integration_sha.is_none()
        || integration_sha.as_deref() == local_default_sha.as_deref()
        || integration_sha.as_deref() == Some(remote_default.sha.as_str());
    let preservation_prefix = format!(
        "aethyme/preservation/enrollment/{}",
        &remote_default.sha[..12]
    );
    let mut preservation_refs = Vec::new();
    if let Some(sha) = &local_default_sha {
        let ref_name = format!("refs/heads/{preservation_prefix}/local-default");
        preservation_refs.push(EnrollmentPreservationRef {
            existing_sha: repo.resolve_ref(&ref_name),
            ref_name,
            target_sha: sha.clone(),
        });
    }
    if let Some(sha) = &integration_sha {
        let ref_name = format!("refs/heads/{preservation_prefix}/integration");
        preservation_refs.push(EnrollmentPreservationRef {
            existing_sha: repo.resolve_ref(&ref_name),
            ref_name,
            target_sha: sha.clone(),
        });
    }

    let mut blockers = generated_tree.blockers.clone();
    if generated_tree.from_schema != 0 {
        blockers.push(
            "the upstream default branch is already enrolled; use deploy verify or repository upgrade instead"
                .into(),
        );
    }
    if planned_paths.is_empty() {
        blockers.push("the upstream default branch has no first-enrollment changes".into());
    }
    if !overlapping_dirty_paths.is_empty() {
        blockers.push(format!(
            "uncommitted paths overlap reviewed enrollment outputs: {}; commit them through the managed pre-commit lane before replanning",
            overlapping_dirty_paths.join(", ")
        ));
    }
    if !live_session_ids.is_empty() {
        blockers.push(format!(
            "live broker sessions must finish before shared enrollment: {}",
            live_session_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !nonterminal_queue_entry_ids.is_empty() {
        blockers.push(format!(
            "nonterminal merge queue work requires reconciliation before enrollment: {}",
            nonterminal_queue_entry_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if hook_manager.kind == HookManagerKind::Foreign {
        blockers.push(
            "core.hooksPath is owned by another hook manager; Aethyme will not overwrite it — integrate the managed hooks explicitly, then replan"
                .into(),
        );
    }
    if !integration_can_rebase_to_upstream {
        blockers.push(
            "local integration contains work distinct from both local and upstream default branches; run preservation-first integration reconciliation"
                .into(),
        );
    }
    for preservation in &preservation_refs {
        if preservation
            .existing_sha
            .as_ref()
            .is_some_and(|sha| sha != &preservation.target_sha)
        {
            blockers.push(format!(
                "preservation ref {} already names different work",
                preservation.ref_name
            ));
        }
    }
    let mut warnings = Vec::new();
    if !disjoint_dirty_paths.is_empty() {
        warnings.push(
            "uncommitted disjoint paths were not proposal inputs; execution uses an isolated worktree and will not synchronize local main while it is dirty"
                .into(),
        );
    }
    if local_ahead_upstream_commits > 0 {
        warnings.push(format!(
            "local default has {local_ahead_upstream_commits} unpushed commit(s); preservation refs retain them and local-main synchronization will remain disabled if histories diverge"
        ));
    }
    let safe = blockers.is_empty();
    let remote_base = EnrollmentRemoteBase {
        remote: remote.into(),
        default_branch_ref: remote_default.ref_name,
        exact_sha: remote_default.sha,
    };
    let local_default = EnrollmentLocalRef {
        ref_name: local_default_ref,
        exact_sha: local_default_sha,
    };
    let integration = EnrollmentLocalRef {
        ref_name: integration_ref,
        exact_sha: integration_sha,
    };
    let digest = FirstEnrollmentDigest {
        schema_version: PLAN_SCHEMA_VERSION,
        remote_base: &remote_base,
        local_default: &local_default,
        integration: &integration,
        local_ahead_upstream_commits,
        local_behind_upstream_commits,
        integration_can_rebase_to_upstream,
        generated_plan_digest: &generated_tree.plan_digest,
        generated_changes: &generated_changes,
        planned_paths: &planned_paths,
        dirty_paths: &dirty_paths,
        overlapping_dirty_paths: &overlapping_dirty_paths,
        disjoint_dirty_paths: &disjoint_dirty_paths,
        live_session_ids: &live_session_ids,
        nonterminal_queue_entry_ids: &nonterminal_queue_entry_ids,
        hook_manager: &hook_manager,
        shared_activation_present,
        shared_activation_sha256: &shared_activation_sha256,
        local_exclude_before_sha256: &local_exclude_before_sha256,
        local_exclude_after_sha256: &local_exclude_after_sha256,
        local_exclude_update_required,
        preservation_refs: &preservation_refs,
        safe,
        blockers: &blockers,
        warnings: &warnings,
    };
    let plan_digest = sha256(
        &serde_json::to_vec(&digest)
            .map_err(|error| format!("serialize enrollment plan: {error}"))?,
    );
    let next_action = if safe {
        format!("aethyme deploy execute --repo . --confirm {plan_digest}")
    } else {
        "resolve every blocker, then regenerate `aethyme deploy plan --repo .`".into()
    };
    let plan = FirstEnrollmentPlan {
        schema_version: PLAN_SCHEMA_VERSION,
        remote_base,
        local_default,
        integration,
        local_ahead_upstream_commits,
        local_behind_upstream_commits,
        integration_can_rebase_to_upstream,
        generated_tree,
        generated_changes,
        planned_paths,
        dirty_paths,
        overlapping_dirty_paths,
        disjoint_dirty_paths,
        live_session_ids,
        nonterminal_queue_entry_ids,
        hook_manager,
        shared_activation_present,
        shared_activation_sha256,
        local_exclude_before_sha256,
        local_exclude_after_sha256,
        local_exclude_update_required,
        preservation_refs,
        safe,
        blockers,
        warnings,
        plan_digest,
        next_action,
    };
    Ok((plan, generated_diff))
}

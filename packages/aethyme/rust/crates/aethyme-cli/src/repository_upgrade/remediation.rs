//! Planning and applying readiness remediation.

use super::*;

fn remediation_actions(
    changes: &[RepositoryTreeChange],
    customizations: &[RepositoryCustomization],
) -> Vec<ReadinessRemediationAction> {
    let mut actions = changes
        .iter()
        .filter(|change| change.action != RepositoryTreeAction::Unchanged)
        .map(|change| {
            let customization = customizations
                .iter()
                .find(|customization| customization.path == change.path);
            let kind = match change.path.as_str() {
                ".aethyme/config.toml" => ReadinessRemediationActionKind::BrokerConfiguration,
                ".gitignore" => ReadinessRemediationActionKind::RuntimeIgnoreBlock,
                ".aethyme/gates.toml" if change.action == RepositoryTreeAction::Create => {
                    ReadinessRemediationActionKind::GatesDraft
                }
                ".aethyme/gates.toml" => ReadinessRemediationActionKind::GeneratedVersionMigration,
                aethyme_enhance::telemetry::STATUS_JSON_PATH
                | aethyme_enhance::telemetry::STATUS_MARKDOWN_PATH => {
                    ReadinessRemediationActionKind::ExperienceStatusProjection
                }
                "AGENTS.md" | "CLAUDE.md"
                    if customization.is_some_and(|item| {
                        item.classification == RepositoryCustomizationClassification::KnownGenerated
                    }) =>
                {
                    ReadinessRemediationActionKind::GeneratedVersionMigration
                }
                "AGENTS.md" | "CLAUDE.md" if change.before_sha256.is_some() => {
                    ReadinessRemediationActionKind::ManagedBlockUpdate
                }
                _ => ReadinessRemediationActionKind::AgentContext,
            };
            let review_required =
                change.requires_resolution || kind == ReadinessRemediationActionKind::GatesDraft;
            ReadinessRemediationAction {
                id: format!("{}:{}", kind.as_str(), change.path),
                kind,
                summary: match kind {
                    ReadinessRemediationActionKind::BrokerConfiguration => {
                        "install missing fixed broker configuration"
                    }
                    ReadinessRemediationActionKind::RuntimeIgnoreBlock => {
                        "update the marked Aethyme runtime ignore block"
                    }
                    ReadinessRemediationActionKind::AgentContext => {
                        "generate missing agent-facing repository context"
                    }
                    ReadinessRemediationActionKind::GatesDraft => {
                        "create an explicitly unreviewed validation-gate draft"
                    }
                    ReadinessRemediationActionKind::ManagedBlockUpdate => {
                        "update only the marked Aethyme-managed policy block"
                    }
                    ReadinessRemediationActionKind::GeneratedVersionMigration => {
                        "migrate a recognized prior generated artifact"
                    }
                    ReadinessRemediationActionKind::ExperienceStatusProjection => {
                        "refresh an ignored experience-status projection"
                    }
                }
                .into(),
                paths: vec![change.path.clone()],
                review_required,
            }
        })
        .collect::<Vec<_>>();
    actions.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.paths.cmp(&right.paths))
    });
    actions
}

fn readiness_plan_digest(plan: &ReadinessRemediationPlan) -> Result<String, String> {
    let mut authorization = plan.clone();
    authorization.applied = false;
    authorization.plan_sha256.clear();
    authorization.next_action.clear();
    Ok(sha256(
        &serde_json::to_vec(&authorization).map_err(|error| error.to_string())?,
    ))
}

pub(crate) fn build_readiness_remediation_plan(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    resolution_file: Option<&Path>,
) -> Result<BuiltReadinessRemediationPlan, String> {
    let repo = git_root(repo_hint)?;
    let mut built = build_plan(
        &repo,
        requested_mode,
        resolution_file,
        None,
        RepositoryPlanIntent::ReadinessRemediation,
    )?;
    built.report.existing_managed_state_digest = repository_state_digest(&repo, built.report.mode)?;
    let before = snapshot_paths(&repo, &built.report.planned_paths)?;
    let changes = built
        .report
        .changes
        .iter()
        .filter(|change| change.action != RepositoryTreeAction::Unchanged)
        .map(|change| ReadinessRemediationTreeChange {
            path: change.path.clone(),
            action: change.action,
            before_sha256: change.before_sha256.clone(),
            after_sha256: change.after_sha256.clone(),
            before_mode: before
                .get(&change.path)
                .and_then(Option::as_ref)
                .map(|entry| entry.file_mode.clone()),
            after_mode: (change.action != RepositoryTreeAction::Delete)
                .then(|| change.file_mode.clone())
                .flatten(),
            ownership: change.ownership,
            requires_resolution: change.requires_resolution,
        })
        .collect::<Vec<_>>();
    let actions = remediation_actions(&built.report.changes, &built.report.customizations);
    let mut report = ReadinessRemediationPlan {
        schema_version: READINESS_REMEDIATION_SCHEMA_VERSION,
        source_head: built.report.repository_head.clone(),
        repository_mode: built.report.mode,
        repository_schema: built.report.from_schema,
        target_schema: built.report.to_schema,
        managed_state_digest: built.report.existing_managed_state_digest.clone(),
        examined_paths: built.report.examined_paths.clone(),
        planned_write_set: built.report.planned_paths.clone(),
        changes,
        customizations: built.report.customizations.clone(),
        required_resolutions: built.report.resolution_choices.clone(),
        dirty_overlapping_paths: built.report.overlapping_dirty_paths.clone(),
        dirty_disjoint_paths: built.report.disjoint_dirty_paths.clone(),
        live_sessions: built.report.active_sessions.clone(),
        relevant_leases: built.report.relevant_leases.clone(),
        actions,
        warnings: built.report.warnings.clone(),
        blockers: built.report.blockers.clone(),
        diff_sha256: built.report.diff_sha256.clone(),
        safe: built.report.safe,
        applied: false,
        plan_sha256: String::new(),
        next_action: String::new(),
    };
    report.plan_sha256 = readiness_plan_digest(&report)?;
    report.next_action = if !report.safe {
        "resolve every listed blocker while preserving unrelated work in place, then regenerate `aethyme broker status readiness plan --diff`"
            .into()
    } else if report.planned_write_set.is_empty() {
        "repository readiness artifacts already match the reviewed generators".into()
    } else {
        format!(
            "review this plan and diff, then run `aethyme broker status readiness apply --confirm {}`",
            report.plan_sha256
        )
    };
    built.report.plan_digest = report.plan_sha256.clone();
    Ok(BuiltReadinessRemediationPlan {
        report,
        remediation_diff: built.migration_diff,
        transaction_plan: built.report,
        proposed_outputs: built.proposed_outputs,
    })
}

pub(crate) fn apply_readiness_remediation(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    confirmation: &str,
    resolution_file: Option<&Path>,
) -> Result<ReadinessRemediationPlan, String> {
    validate_plan_digest(confirmation)
        .map_err(|_| "--confirm must be the full 64-character plan SHA-256".to_string())?;
    let repo = git_root(repo_hint)?;
    let _lock = acquire_upgrade_lock(&repo)?;
    refuse_unjournaled_in_progress_marker(&repo, requested_mode)?;
    let built = build_readiness_remediation_plan(&repo, requested_mode, resolution_file)?;
    if !built.report.safe {
        return Err(format!(
            "readiness remediation is blocked: {}",
            built.report.blockers.join("; ")
        ));
    }
    if built.report.plan_sha256 != confirmation {
        return Err(format!(
            "repository changed after review; expected confirmation {}, received {confirmation}; regenerate the readiness plan",
            built.report.plan_sha256
        ));
    }
    if built.report.planned_write_set.is_empty() {
        return Ok(built.report);
    }
    ensure_apply_worktree_safe(&repo, &built.transaction_plan, None)?;
    let marker_path = built
        .report
        .planned_write_set
        .iter()
        .any(|path| path == built.report.repository_mode.marker_path())
        .then(|| built.report.repository_mode.marker_path());
    let transaction = RepositoryTransactionPlan {
        plan_digest: &built.report.plan_sha256,
        repository_head: &built.report.source_head,
        existing_managed_state_digest: &built.report.managed_state_digest,
        mode: built.report.repository_mode,
        marker_path,
        recovery_command: READINESS_RECOVERY_COMMAND,
        require_reviewed_before_state: true,
        changes: &built.transaction_plan.changes,
    };
    execute_repository_transaction(&repo, &transaction, &built.proposed_outputs, || {
        verify_deployment(
            &repo,
            built.report.repository_mode,
            &built.report.customizations,
        )
    })?;
    let mut report = built.report;
    report.applied = true;
    report.next_action = match report.repository_mode {
        RepositoryMode::Canonical => {
            "review and commit the remediated repository files; generated gates remain unreviewed until reviewed = true"
                .into()
        }
        RepositoryMode::LocalOnly => {
            "local-only readiness remediation complete; other clones remain unchanged".into()
        }
    };
    Ok(report)
}

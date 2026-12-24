//! Regenerating the reviewed tree and applying it.

use super::*;

pub(super) fn apply_with_resolution_file(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    confirmation: &str,
    resolution_file: Option<&Path>,
) -> Result<RepositoryUpgradePlan, String> {
    apply_with_resolution_file_excluding_session(
        repo_hint,
        requested_mode,
        confirmation,
        resolution_file,
        None,
    )
}

pub(super) fn apply_with_resolution_file_excluding_session(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    confirmation: &str,
    resolution_file: Option<&Path>,
    excluded_session_id: Option<i64>,
) -> Result<RepositoryUpgradePlan, String> {
    validate_plan_digest(confirmation)
        .map_err(|_| "--confirm must be the full 64-character plan SHA-256".to_string())?;
    let repo = git_root(repo_hint)?;
    let _lock = acquire_upgrade_lock(&repo)?;
    refuse_unjournaled_in_progress_marker(&repo, requested_mode)?;
    let built = build_plan(
        repo_hint,
        requested_mode,
        resolution_file,
        excluded_session_id,
        RepositoryPlanIntent::SchemaUpgrade,
    )?;
    let proposed_outputs = built.proposed_outputs;
    let mut before = built.report;
    if !before.safe {
        return Err(format!(
            "repository upgrade is blocked: {}",
            before.blockers.join("; ")
        ));
    }
    if before.plan_digest != confirmation {
        return Err(format!(
            "repository changed after review; expected confirmation {}, received {confirmation}; regenerate the plan",
            before.plan_digest
        ));
    }
    if before.migrations.is_empty() {
        return Ok(before);
    }

    ensure_apply_worktree_safe(&repo, &before, excluded_session_id)?;
    let transaction = RepositoryTransactionPlan {
        plan_digest: &before.plan_digest,
        repository_head: &before.repository_head,
        existing_managed_state_digest: &before.existing_managed_state_digest,
        mode: before.mode,
        marker_path: Some(before.mode.marker_path()),
        recovery_command: "aethyme upgrade recover",
        require_reviewed_before_state: false,
        changes: &before.changes,
    };
    execute_repository_transaction(&repo, &transaction, &proposed_outputs, || {
        verify_deployment(&repo, before.mode, &before.customizations)
    })?;
    before.applied = true;
    before.next_action = match before.mode {
        RepositoryMode::Canonical => {
            "review and commit the migrated repository files; retain `aethyme deploy verify` in CI"
                .into()
        }
        RepositoryMode::LocalOnly => {
            "local-only repository migration complete; other clones remain unchanged".into()
        }
    };
    Ok(before)
}

pub(super) fn migrate_canonical(
    repo: &Path,
    customizations: &[RepositoryCustomization],
) -> Result<(), String> {
    aethyme_broker::init::scaffold(repo).map_err(|error| error.to_string())?;
    apply_customization_migrations(repo, RepositoryMode::Canonical, customizations)
}

pub(super) fn migrate_local(
    repo: &Path,
    customizations: &[RepositoryCustomization],
) -> Result<(), String> {
    aethyme_broker::init::scaffold_local(repo).map_err(|error| error.to_string())?;
    apply_customization_migrations(repo, RepositoryMode::LocalOnly, customizations)
}

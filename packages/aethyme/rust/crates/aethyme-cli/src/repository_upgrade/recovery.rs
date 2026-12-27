//! Recovering an interrupted transaction.

use super::*;

pub(crate) fn recover(
    repo_hint: &Path,
    plan_digest: &str,
) -> Result<RepositoryUpgradeRecovery, String> {
    recover_for_command(repo_hint, plan_digest, "aethyme upgrade recover", None)
}

pub(crate) fn recover_readiness_remediation(
    repo_hint: &Path,
    plan_digest: &str,
) -> Result<RepositoryUpgradeRecovery, String> {
    recover_for_command(
        repo_hint,
        plan_digest,
        READINESS_RECOVERY_COMMAND,
        Some(LEGACY_READINESS_RECOVERY_COMMAND),
    )
}

fn recover_for_command(
    repo_hint: &Path,
    plan_digest: &str,
    expected_recovery_command: &str,
    legacy_recovery_command: Option<&str>,
) -> Result<RepositoryUpgradeRecovery, String> {
    validate_plan_digest(plan_digest)?;
    let repo = git_root(repo_hint)?;
    let _lock = acquire_upgrade_lock(&repo)?;
    let (path, journal) = read_rollback_journal(&repo, plan_digest)?;
    if journal.recovery_command != expected_recovery_command
        && Some(journal.recovery_command.as_str()) != legacy_recovery_command
    {
        return Err(format!(
            "plan {plan_digest} belongs to `{}`; recover it through that exact command",
            journal.recovery_command
        ));
    }
    let current_head = git(&repo, &["rev-parse", "HEAD"])?;
    if current_head != journal.repository_head {
        return Err(format!(
            "recovery refused: repository HEAD moved from {} to {current_head} after the interrupted upgrade",
            journal.repository_head
        ));
    }
    verify_recovery_state_is_known(&repo, &journal)?;
    let mut ordered = journal
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| journal.marker_path.as_deref() != Some(entry.path.as_str()))
        .collect::<Vec<_>>();
    ordered.extend(
        journal
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| journal.marker_path.as_deref() == Some(entry.path.as_str())),
    );
    let mut restored = 0;
    for (index, entry) in ordered {
        restore_transaction_entry(&repo, &journal, entry, index)?;
        restored += 1;
        if restored == 1 {
            crash_if_requested("after_first_recovery_restore");
        }
    }
    crash_if_requested("after_recovery_restores");
    for entry in &journal.entries {
        verify_before_entry(&repo, entry)?;
    }
    cleanup_transaction_artifacts(&repo, &journal)?;
    crash_if_requested("after_recovery_cleanup");
    remove_file_durable(&path)?;
    let restored_paths = journal
        .entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    Ok(RepositoryUpgradeRecovery {
        schema_version: TRANSACTION_SCHEMA_VERSION,
        plan_digest: plan_digest.into(),
        recovered: true,
        restored_paths,
        next_action: "review the restored repository, then create and confirm a fresh upgrade plan"
            .into(),
    })
}

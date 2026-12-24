//! The repository replacement transaction.

use super::*;

#[cfg(debug_assertions)]
pub(super) fn crash_if_requested(point: &str) {
    if std::env::var("AETHYME_TEST_UPGRADE_CRASH").as_deref() == Ok(point) {
        std::process::exit(CRASH_EXIT_CODE);
    }
}

#[cfg(not(debug_assertions))]
pub(super) fn crash_if_requested(_point: &str) {}

pub(crate) fn execute_repository_transaction(
    repo: &Path,
    plan: &RepositoryTransactionPlan<'_>,
    outputs: &[ProposedOutput],
    verify_result: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let active_managed_state_digest = repository_state_digest(repo, plan.mode)?;
    if plan.require_reviewed_before_state
        && active_managed_state_digest != plan.existing_managed_state_digest
    {
        return Err(
            "managed repository state changed after the plan was reviewed; no repository files were replaced"
                .into(),
        );
    }
    let journal = build_rollback_journal(repo, plan, outputs)?;
    if repository_state_digest(repo, plan.mode)? != active_managed_state_digest {
        return Err(
            "managed repository state changed while the rollback journal was being prepared; no repository files were replaced"
                .into(),
        );
    }
    let journal_path = journal_path(repo, plan.plan_digest)?;
    write_rollback_journal(&journal_path, &journal)?;
    crash_if_requested("after_journal");
    let result: Result<(), String> = (|| {
        prepare_replacement_files(repo, &journal, outputs)?;
        crash_if_requested("after_replacements_prepared");
        let mut replaced = 0;
        for entry in journal
            .entries
            .iter()
            .filter(|entry| journal.marker_path.as_deref() != Some(entry.path.as_str()))
        {
            verify_before_entry(repo, entry)?;
            apply_transaction_entry(repo, entry)?;
            replaced += 1;
            if replaced == 1 {
                crash_if_requested("after_first_replacement");
            }
        }
        crash_if_requested("after_replacements");
        for entry in journal
            .entries
            .iter()
            .filter(|entry| journal.marker_path.as_deref() != Some(entry.path.as_str()))
        {
            verify_after_entry(repo, entry)?;
        }
        if let Some(marker_path) = journal.marker_path.as_deref() {
            let marker = journal
                .entries
                .iter()
                .find(|entry| entry.path == marker_path)
                .ok_or_else(|| {
                    "reviewed migration does not contain the repository marker".to_string()
                })?;
            verify_before_entry(repo, marker)?;
            apply_transaction_entry(repo, marker)?;
            crash_if_requested("after_marker");
        }
        for entry in &journal.entries {
            verify_after_entry(repo, entry)?;
        }
        verify_result()?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(format!(
            "{error}; rollback journal retained — run `{} --plan {}`",
            plan.recovery_command, plan.plan_digest
        ));
    }
    cleanup_transaction_artifacts(repo, &journal).map_err(|error| {
        format!(
            "{error}; rollback journal retained — run `{} --plan {}`",
            plan.recovery_command, plan.plan_digest
        )
    })?;
    remove_file_durable(&journal_path).map_err(|error| {
        format!(
            "{error}; verified migration completed but journal cleanup must be reconciled with `{} --plan {}`",
            plan.recovery_command, plan.plan_digest
        )
    })?;
    Ok(())
}

//! Verifying and restoring journaled state.

use super::*;

pub(super) fn verify_recovery_state_is_known(
    repo: &Path,
    journal: &UpgradeRollbackJournal,
) -> Result<(), String> {
    for entry in &journal.entries {
        let actual = backup_path(&repo.join(&entry.path))?;
        let known_target = match actual.as_ref() {
            None => entry.before.is_none() || entry.action == RepositoryTreeAction::Delete,
            Some(actual) => {
                entry.before.as_ref().is_some_and(|before| {
                    before.sha256 == actual.sha256 && before.file_mode == actual.file_mode
                }) || (entry.after_sha256.as_deref() == Some(actual.sha256.as_str())
                    && entry.after_mode.as_deref() == Some(actual.file_mode.as_str()))
            }
        };
        if !known_target {
            return Err(format!(
                "recovery refused: {} changed after the interrupted upgrade; preserve that work and resolve it explicitly",
                entry.path
            ));
        }
        if let Some(relative) = &entry.replacement_path
            && let Some(replacement) = backup_path(&repo.join(relative))?
            && (entry.after_sha256.as_deref() != Some(replacement.sha256.as_str())
                || entry.after_mode.as_deref() != Some(replacement.file_mode.as_str()))
        {
            return Err(format!(
                "recovery replacement hash mismatch for {}",
                entry.path
            ));
        }
        if let Some(relative) = &entry.tombstone_path
            && let Some(tombstone) = backup_path(&repo.join(relative))?
            && !entry.before.as_ref().is_some_and(|before| {
                before.sha256 == tombstone.sha256 && before.file_mode == tombstone.file_mode
            })
        {
            return Err(format!(
                "recovery tombstone hash mismatch for {}",
                entry.path
            ));
        }
    }
    Ok(())
}

pub(super) fn restore_transaction_entry(
    repo: &Path,
    journal: &UpgradeRollbackJournal,
    entry: &UpgradeRollbackEntry,
    index: usize,
) -> Result<(), String> {
    let target = repo.join(&entry.path);
    if let Some(before) = &entry.before {
        let recovery_relative =
            sibling_transaction_path(&entry.path, &journal.plan_digest, index, "recovery")?;
        let recovery = repo.join(&recovery_relative);
        match backup_path(&recovery)? {
            None => write_new_file_durable(&recovery, &before.bytes, Some(&before.file_mode))?,
            Some(existing)
                if existing.sha256 == before.sha256 && existing.file_mode == before.file_mode => {}
            Some(_) => {
                return Err(format!(
                    "recovery temporary file for {} is not the journaled before-state",
                    entry.path
                ));
            }
        }
        std::fs::rename(&recovery, &target)
            .map_err(|error| format!("restore {}: {error}", entry.path))?;
        sync_parent(&target)?;
    } else if target.exists() {
        let removed_relative = entry
            .replacement_path
            .clone()
            .unwrap_or(sibling_transaction_path(
                &entry.path,
                &journal.plan_digest,
                index,
                "recovery-removed",
            )?);
        let removed = repo.join(&removed_relative);
        if removed.exists() {
            return Err(format!(
                "recovery cannot remove {} while its transaction temporary file also exists",
                entry.path
            ));
        }
        std::fs::rename(&target, &removed)
            .map_err(|error| format!("remove created output {}: {error}", entry.path))?;
        sync_parent(&target)?;
        remove_file_durable(&removed)?;
    }
    Ok(())
}

pub(super) fn verify_before_entry(repo: &Path, entry: &UpgradeRollbackEntry) -> Result<(), String> {
    let actual = backup_path(&repo.join(&entry.path))?;
    match (&entry.before, actual) {
        (None, None) => Ok(()),
        (Some(before), Some(actual))
            if before.sha256 == actual.sha256 && before.file_mode == actual.file_mode =>
        {
            Ok(())
        }
        _ => Err(format!("recovery verification failed for {}", entry.path)),
    }
}

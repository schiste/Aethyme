//! Applying, verifying and cleaning one journal entry.

use super::*;

pub(super) fn prepare_replacement_files(
    repo: &Path,
    journal: &UpgradeRollbackJournal,
    outputs: &[ProposedOutput],
) -> Result<(), String> {
    for entry in &journal.entries {
        let Some(relative) = entry.replacement_path.as_deref() else {
            continue;
        };
        let output = outputs
            .iter()
            .find(|output| output.path == entry.path)
            .ok_or_else(|| format!("missing reviewed output {}", entry.path))?;
        let bytes = output
            .bytes
            .as_deref()
            .ok_or_else(|| format!("reviewed output {} has no content", entry.path))?;
        let path = repo.join(relative);
        write_new_file_durable(&path, bytes, entry.after_mode.as_deref())
            .map_err(|error| format!("prepare replacement for {}: {error}", entry.path))?;
    }
    Ok(())
}

pub(super) fn apply_transaction_entry(
    repo: &Path,
    entry: &UpgradeRollbackEntry,
) -> Result<(), String> {
    let target = repo.join(&entry.path);
    match entry.action {
        RepositoryTreeAction::Create | RepositoryTreeAction::Update => {
            let replacement = repo.join(
                entry
                    .replacement_path
                    .as_deref()
                    .ok_or_else(|| format!("missing replacement path for {}", entry.path))?,
            );
            std::fs::rename(&replacement, &target)
                .map_err(|error| format!("atomically replace {}: {error}", entry.path))?;
            sync_parent(&target)?;
        }
        RepositoryTreeAction::Delete => {
            if target.exists() {
                let tombstone = repo.join(
                    entry
                        .tombstone_path
                        .as_deref()
                        .ok_or_else(|| format!("missing tombstone path for {}", entry.path))?,
                );
                if tombstone.exists() {
                    return Err(format!(
                        "rollback tombstone already exists for {}",
                        entry.path
                    ));
                }
                std::fs::rename(&target, &tombstone)
                    .map_err(|error| format!("atomically remove {}: {error}", entry.path))?;
                sync_parent(&target)?;
            }
        }
        RepositoryTreeAction::Unchanged => {}
    }
    Ok(())
}

pub(super) fn verify_after_entry(repo: &Path, entry: &UpgradeRollbackEntry) -> Result<(), String> {
    let actual = backup_path(&repo.join(&entry.path))?;
    match entry.action {
        RepositoryTreeAction::Delete if actual.is_none() => Ok(()),
        RepositoryTreeAction::Delete => {
            Err(format!("verify deletion {}: path still exists", entry.path))
        }
        RepositoryTreeAction::Create | RepositoryTreeAction::Update => {
            let actual =
                actual.ok_or_else(|| format!("verify output {}: path is missing", entry.path))?;
            if Some(actual.sha256.as_str()) != entry.after_sha256.as_deref()
                || Some(actual.file_mode.as_str()) != entry.after_mode.as_deref()
            {
                return Err(format!(
                    "verify output {}: hash or mode differs from plan",
                    entry.path
                ));
            }
            Ok(())
        }
        RepositoryTreeAction::Unchanged => Ok(()),
    }
}

pub(super) fn cleanup_transaction_artifacts(
    repo: &Path,
    journal: &UpgradeRollbackJournal,
) -> Result<(), String> {
    for entry in &journal.entries {
        for relative in [&entry.replacement_path, &entry.tombstone_path]
            .into_iter()
            .flatten()
        {
            let path = repo.join(relative);
            match std::fs::symlink_metadata(&path) {
                Ok(_) => remove_file_durable(&path)
                    .map_err(|error| format!("remove transaction artifact {relative}: {error}"))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("inspect transaction artifact: {error}")),
            }
        }
    }
    Ok(())
}

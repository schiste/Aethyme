//! Backing up and journaling before replacement.

use super::*;

pub(super) fn sibling_transaction_path(
    relative: &str,
    plan_digest: &str,
    index: usize,
    suffix: &str,
) -> Result<String, String> {
    validate_relative_journal_path(relative)?;
    let path = Path::new(relative);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("upgrade path {relative} has no valid file name"))?;
    let name = format!(
        ".{file_name}.aethyme-upgrade-{}-{index}.{suffix}",
        &plan_digest[..12]
    );
    let sibling = path.parent().unwrap_or_else(|| Path::new("")).join(name);
    sibling
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| "repository upgrade paths must be valid UTF-8".to_string())
}

pub(super) fn backup_path(path: &Path) -> Result<Option<UpgradeBackup>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "inspect rollback source {}: {error}",
                path.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "rollback source {} must be a regular non-symlink file",
            path.display()
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("read rollback source {}: {error}", path.display()))?;
    Ok(Some(UpgradeBackup {
        sha256: sha256(&bytes),
        file_mode: regular_file_mode(&metadata),
        bytes,
    }))
}

pub(super) fn build_rollback_journal(
    repo: &Path,
    plan: &RepositoryTransactionPlan<'_>,
    outputs: &[ProposedOutput],
) -> Result<UpgradeRollbackJournal, String> {
    let entries = outputs
        .iter()
        .enumerate()
        .map(|(index, output)| {
            let before = backup_path(&repo.join(&output.path))?;
            let planned_change = plan
                .changes
                .iter()
                .find(|change| change.path == output.path)
                .ok_or_else(|| format!("missing reviewed change {}", output.path))?;
            let before_sha256 = before.as_ref().map(|entry| entry.sha256.as_str());
            if plan.require_reviewed_before_state
                && before_sha256 != planned_change.before_sha256.as_deref()
            {
                return Err(format!(
                    "repository path {} changed after the plan was reviewed; no repository files were replaced",
                    output.path
                ));
            }
            let after_sha256 = output.bytes.as_deref().map(sha256);
            if after_sha256 != planned_change.after_sha256
                || output.action != planned_change.action
                || output.file_mode != planned_change.file_mode
            {
                return Err(format!(
                    "reviewed output {} does not match the authorized plan",
                    output.path
                ));
            }
            let replacement_path = (output.action != RepositoryTreeAction::Delete)
                .then(|| {
                    sibling_transaction_path(&output.path, plan.plan_digest, index, "replacement")
                })
                .transpose()?;
            let tombstone_path = (output.action == RepositoryTreeAction::Delete)
                .then(|| {
                    sibling_transaction_path(&output.path, plan.plan_digest, index, "removed")
                })
                .transpose()?;
            for artifact in [&replacement_path, &tombstone_path].into_iter().flatten() {
                match std::fs::symlink_metadata(repo.join(artifact)) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => {
                        return Err(format!(
                            "transaction artifact path {artifact} already exists; preserve or remove it before creating a fresh plan"
                        ));
                    }
                    Err(error) => {
                        return Err(format!("inspect transaction artifact {artifact}: {error}"));
                    }
                }
            }
            Ok(UpgradeRollbackEntry {
                path: output.path.clone(),
                action: output.action,
                before,
                after_sha256,
                after_mode: output.file_mode.clone(),
                replacement_path,
                tombstone_path,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(UpgradeRollbackJournal {
        schema_version: TRANSACTION_SCHEMA_VERSION,
        plan_digest: plan.plan_digest.into(),
        repository_head: plan.repository_head.into(),
        existing_managed_state_digest: plan.existing_managed_state_digest.into(),
        mode: plan.mode,
        marker_path: plan.marker_path.map(str::to_string),
        recovery_command: plan.recovery_command.into(),
        entries,
    })
}

pub(super) fn write_rollback_journal(
    path: &Path,
    journal: &UpgradeRollbackJournal,
) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            return Err(format!(
                "rollback journal already exists for plan {}; run `{} --plan {}`",
                journal.plan_digest, journal.recovery_command, journal.plan_digest
            ));
        }
        Ok(_) => {
            return Err(format!(
                "rollback journal path {} must be a regular non-symlink file",
                path.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("inspect rollback journal path: {error}")),
    }
    let mut bytes = serde_json::to_vec_pretty(journal).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    if bytes.len() > JOURNAL_MAX_BYTES {
        return Err(format!(
            "rollback journal would exceed the {} MiB safety limit; no repository files were replaced",
            JOURNAL_MAX_BYTES / 1024 / 1024
        ));
    }
    atomic_write_durable(path, &bytes, true)
}

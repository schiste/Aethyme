//! Reading and validating a rollback journal.

use super::*;

pub(super) fn read_rollback_journal(
    repo: &Path,
    plan_digest: &str,
) -> Result<(PathBuf, UpgradeRollbackJournal), String> {
    validate_plan_digest(plan_digest)?;
    let path = journal_path(repo, plan_digest)?;
    let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
        format!(
            "no rollback journal for plan {plan_digest}: {error}; an in-progress marker alone never authorizes retry"
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("rollback journal must be a regular non-symlink file".into());
    }
    if metadata.len() > JOURNAL_MAX_BYTES as u64 {
        return Err("rollback journal exceeds the 64 MiB recovery limit".into());
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("read rollback journal: {error}"))?;
    let journal: UpgradeRollbackJournal = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid rollback journal: {error}"))?;
    validate_rollback_journal(&journal, plan_digest)?;
    Ok((path, journal))
}

pub(super) const READINESS_RECOVERY_COMMAND: &str = "aethyme broker status readiness recover";

pub(super) const LEGACY_READINESS_RECOVERY_COMMAND: &str = "aethyme broker readiness recover";

fn validate_rollback_journal(
    journal: &UpgradeRollbackJournal,
    plan_digest: &str,
) -> Result<(), String> {
    if journal.schema_version != TRANSACTION_SCHEMA_VERSION {
        return Err(format!(
            "unsupported rollback journal schema {}; expected {TRANSACTION_SCHEMA_VERSION}",
            journal.schema_version
        ));
    }
    if journal.plan_digest != plan_digest {
        return Err("rollback journal plan digest does not match --plan".into());
    }
    validate_sha256(
        &journal.existing_managed_state_digest,
        "journaled managed state",
    )?;
    if journal
        .marker_path
        .as_deref()
        .is_some_and(|path| path != journal.mode.marker_path())
    {
        return Err("rollback journal marker path does not match its repository mode".into());
    }
    if journal.recovery_command != "aethyme upgrade recover"
        && journal.recovery_command != READINESS_RECOVERY_COMMAND
        && journal.recovery_command != LEGACY_READINESS_RECOVERY_COMMAND
    {
        return Err("rollback journal contains an unsupported recovery command".into());
    }
    let mut paths = BTreeSet::new();
    if journal.entries.is_empty() {
        return Err("rollback journal contains no repository changes".into());
    }
    for (index, entry) in journal.entries.iter().enumerate() {
        validate_relative_journal_path(&entry.path)?;
        if !paths.insert(entry.path.clone()) {
            return Err(format!("rollback journal repeats path {}", entry.path));
        }
        if let Some(before) = &entry.before
            && sha256(&before.bytes) != before.sha256
        {
            return Err(format!("rollback backup hash mismatch for {}", entry.path));
        }
        if let Some(before) = &entry.before {
            validate_sha256(&before.sha256, "rollback backup")?;
            validate_file_mode(&before.file_mode)?;
        }
        if let Some(after) = &entry.after_sha256 {
            validate_sha256(after, "reviewed output")?;
        }
        if let Some(mode) = &entry.after_mode {
            validate_file_mode(mode)?;
        }
        let expected_replacement = matches!(
            entry.action,
            RepositoryTreeAction::Create | RepositoryTreeAction::Update
        )
        .then(|| sibling_transaction_path(&entry.path, &journal.plan_digest, index, "replacement"))
        .transpose()?;
        let expected_tombstone = (entry.action == RepositoryTreeAction::Delete)
            .then(|| sibling_transaction_path(&entry.path, &journal.plan_digest, index, "removed"))
            .transpose()?;
        if entry.replacement_path != expected_replacement
            || entry.tombstone_path != expected_tombstone
        {
            return Err(format!(
                "rollback journal transaction paths are invalid for {}",
                entry.path
            ));
        }
        match entry.action {
            RepositoryTreeAction::Create | RepositoryTreeAction::Update
                if entry.after_sha256.is_some() && entry.after_mode.is_some() => {}
            RepositoryTreeAction::Delete if entry.after_sha256.is_none() => {}
            RepositoryTreeAction::Unchanged => {
                return Err(format!(
                    "rollback journal contains unchanged path {}",
                    entry.path
                ));
            }
            _ => {
                return Err(format!(
                    "rollback journal action and output disagree for {}",
                    entry.path
                ));
            }
        }
    }
    if let Some(marker_path) = journal.marker_path.as_deref() {
        let marker = journal
            .entries
            .iter()
            .find(|entry| entry.path == marker_path)
            .ok_or("rollback journal does not contain the repository marker")?;
        if !matches!(
            marker.action,
            RepositoryTreeAction::Create | RepositoryTreeAction::Update
        ) {
            return Err("rollback journal does not install the repository marker last".into());
        }
    }
    Ok(())
}

fn validate_sha256(value: &str, label: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{label} contains an invalid SHA-256"));
    }
    Ok(())
}

fn validate_file_mode(mode: &str) -> Result<(), String> {
    if matches!(mode, "100644" | "100755") {
        Ok(())
    } else {
        Err(format!("rollback journal contains unsupported mode {mode}"))
    }
}

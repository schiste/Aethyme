//! The refresh journal: write, apply, roll back, verify.

use super::*;

pub(super) fn write_journal(path: &Path, journal: &GraphRefreshJournal) -> Result<(), String> {
    let bytes = serde_json::to_vec(journal).map_err(|error| error.to_string())?;
    let temporary = path.with_extension("rollback.json.tmp");
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("create graph refresh journal: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("protect graph refresh journal: {error}"))?;
    }
    file.write_all(&bytes)
        .map_err(|error| format!("write graph refresh journal: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("sync graph refresh journal: {error}"))?;
    std::fs::rename(&temporary, path)
        .map_err(|error| format!("publish graph refresh journal: {error}"))?;
    sync_parent(path)
}

pub(super) fn apply_journal_forward(
    repo: &Path,
    journal: &GraphRefreshJournal,
) -> Result<(), String> {
    let mut applied = 0usize;
    for entry in &journal.entries {
        if path_crosses_symlink(repo, &entry.path)? {
            return Err(format!(
                "graph output path {} crosses a symlink",
                entry.path
            ));
        }
        let current = read_active_file(repo, &entry.path)?;
        if same_file(current.as_ref(), entry.after.as_ref()) {
            continue;
        }
        if !same_file(current.as_ref(), entry.before.as_ref()) {
            return Err(format!(
                "graph output {} contains unreviewed bytes; recovery refuses to overwrite it",
                entry.path
            ));
        }
        let target = repo.join(&entry.path);
        match &entry.after {
            Some(after) => atomic_replace(&target, after, &journal.plan_sha256)?,
            None => {
                if target.exists() {
                    std::fs::remove_file(&target)
                        .map_err(|error| format!("delete graph output {}: {error}", entry.path))?;
                    sync_parent(&target)?;
                }
            }
        }
        applied += 1;
        crash_after_applied_file_for_test(applied);
    }
    verify_journal_after(repo, journal)
}

pub(super) fn rollback_journal(repo: &Path, journal: &GraphRefreshJournal) -> Result<(), String> {
    for entry in journal.entries.iter().rev() {
        let target = repo.join(&entry.path);
        match &entry.before {
            Some(before) => atomic_replace(&target, before, &journal.plan_sha256)?,
            None => {
                if target.exists() {
                    std::fs::remove_file(&target).map_err(|error| {
                        format!("remove newly-created graph output {}: {error}", entry.path)
                    })?;
                    sync_parent(&target)?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn verify_journal_after(
    repo: &Path,
    journal: &GraphRefreshJournal,
) -> Result<(), String> {
    for entry in &journal.entries {
        let current = read_active_file(repo, &entry.path)?;
        if !same_file(current.as_ref(), entry.after.as_ref()) {
            return Err(format!(
                "post-refresh verification failed for {}",
                entry.path
            ));
        }
    }
    Ok(())
}

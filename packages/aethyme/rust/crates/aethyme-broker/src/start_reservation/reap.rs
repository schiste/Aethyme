//! Removing what a dead start left behind.

use super::*;

/// Reap reservations whose owner died. The caller must hold the wide
/// lifecycle lock (invariant 3). `delete_branch_at` deletes `branch` only if
/// it still names `base`; it is the caller's checked deletion.
pub(crate) fn reap_stale(
    main_root: &Path,
    branch_tip: impl Fn(&str) -> Option<String>,
    delete_branch_at: impl Fn(&str, &str) -> Result<(), String>,
) -> ReapReport {
    let mut report = ReapReport::default();
    let Some(directory) = existing_reservations_directory(main_root) else {
        return report;
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| !name.ends_with(RESERVATION_SUFFIX))
        {
            continue;
        }
        let Ok(file) = open_existing(&path) else {
            continue;
        };
        match file.try_lock() {
            Ok(()) => {}
            // Live: its start is still running (invariant 2).
            Err(_) => continue,
        }
        if !same_inode(&path, &file) {
            // Released (and unlinked) while we opened it.
            file.unlock().ok();
            continue;
        }
        if let Some(record) = read_record(&file) {
            match reap_leftovers(&record, &branch_tip, &delete_branch_at) {
                Ok((directory_removed, branch_removed)) => {
                    report.removed_directories += usize::from(directory_removed);
                    report.removed_branches += usize::from(branch_removed);
                }
                Err(reason) => report.retained.push(reason),
            }
        }
        // A record that cannot be read was written by a start that died
        // before its destination existed (invariant 1: file first).
        crate::warn_unrecorded(
            "remove a dead start reservation file",
            std::fs::remove_file(&path),
        );
        file.unlock().ok();
        report.reaped += 1;
    }
    report
}

fn reap_leftovers(
    record: &ReservationRecord,
    branch_tip: &impl Fn(&str) -> Option<String>,
    delete_branch_at: &impl Fn(&str, &str) -> Result<(), String>,
) -> Result<(bool, bool), String> {
    let path = &record.worktree_path;
    let directory_removed = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            // `remove_dir` refuses a nonempty directory, so a partial or
            // complete checkout is never removed here.
            match std::fs::remove_dir(path) {
                Ok(()) => true,
                Err(_) => {
                    return Err(format!(
                        "dead start left {} with contents (branch {}); the existing recovery lanes own it",
                        path.display(),
                        record.branch
                    ));
                }
            }
        }
        _ => {
            return Err(format!(
                "dead start's destination {} is not a directory; left in place",
                path.display()
            ));
        }
    };
    if path.join(".git").exists() {
        return Ok((directory_removed, false));
    }
    let branch_removed = match branch_tip(&record.branch) {
        Some(tip) if tip == record.base => {
            delete_branch_at(&record.branch, &record.base).map_err(|error| {
                format!(
                    "dead start left branch {} at its base; deleting it failed: {error}",
                    record.branch
                )
            })?;
            true
        }
        Some(_) => {
            return Err(format!(
                "dead start's branch {} moved past its base; left in place",
                record.branch
            ));
        }
        None => false,
    };
    Ok((directory_removed, branch_removed))
}

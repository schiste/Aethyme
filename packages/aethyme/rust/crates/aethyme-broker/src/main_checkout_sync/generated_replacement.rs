//! Replacing generated files: this removes and restores files.

use super::*;

/// `.aethyme/run/main-checkout-replaced`, created when missing.
pub(crate) fn backup_root(main_root: &Path) -> Result<std::path::PathBuf, String> {
    crate::file_lock::repository_run_directory(main_root)
        .map(|run| run.join("main-checkout-replaced"))
        .map_err(|error| format!("could not prepare the generated-file backup: {error}"))
}

/// Remove backup sets past their age or beyond the newest
/// [`BACKUP_SETS_KEPT`]. Only directories named by an epoch-ms number are
/// considered; anything else there is left.
pub(super) fn prune_backups(root: &Path, now_ms: i64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut sets = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let stamp = entry.file_name().to_str()?.parse::<i64>().ok()?;
            Some((stamp, entry.path()))
        })
        .collect::<Vec<_>>();
    sets.sort_by_key(|set| std::cmp::Reverse(set.0));
    for (index, (stamp, path)) in sets.into_iter().enumerate() {
        let expired =
            index >= BACKUP_SETS_KEPT || now_ms.saturating_sub(stamp) > BACKUP_RETENTION_MS;
        if expired && std::fs::remove_dir_all(&path).is_ok() {
            crate::phase_telemetry::add("main_checkout_generated_backups_pruned", Duration::ZERO);
        }
    }
}

/// Back up and restore each proven file to its index (committed) content,
/// after re-checking its bytes against the proof. Returns the verified
/// backup set.
///
/// Each backup is checked against the proven blob and flushed to disk before
/// anything is replaced. One window remains: a write to a file between its
/// re-hash here and `checkout-index` replacing it would be lost from the
/// working tree (the backup holds the proven bytes, not that write). It is
/// one process start long, and the files are generator output nobody is
/// meant to edit in place.
pub(crate) fn replace_generated_files(
    checkout: &GitRepo,
    main_root: &Path,
    replace: &[Replacement],
) -> Result<std::path::PathBuf, String> {
    let paths = replace
        .iter()
        .map(|replacement| replacement.path.clone())
        .collect::<Vec<_>>();
    let current = checkout
        .hash_working_files(&paths)
        .map_err(|error| format!("could not re-read generated files: {}", first_line(&error)))?;
    if current
        .iter()
        .zip(replace)
        .any(|(blob, replacement)| *blob != replacement.blob)
    {
        return Err("a generated file changed after it was proven; nothing was replaced".into());
    }
    let root = backup_root(main_root)?;
    let now = crate::clock::epoch_ms();
    prune_backups(&root, now);
    let backup = root.join(now.to_string());
    for replacement in replace {
        let target = backup.join(&replacement.path);
        let copied = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(main_root.join(&replacement.path), &target).map(|_| ()))
            .and_then(|()| std::fs::File::open(&target)?.sync_all());
        if let Err(error) = copied {
            return Err(format!(
                "could not back up {}: {error}; nothing was replaced",
                replacement.path
            ));
        }
        match checkout.hash_file_as(&replacement.path, &target) {
            Ok(blob) if blob == replacement.blob => {}
            _ => {
                return Err(format!(
                    "the backup of {} does not match its proven content; nothing was replaced",
                    replacement.path
                ));
            }
        }
    }
    if let Some(directory) = backup.parent()
        && let Ok(handle) = std::fs::File::open(directory)
    {
        handle.sync_all().ok();
    }
    checkout
        .restore_working_files_from_index(&paths)
        .map_err(|error| {
            format!(
                "could not restore generated files (backup in {}): {}",
                backup.display(),
                first_line(&error)
            )
        })?;
    add_count("main_checkout_generated_replaced", paths.len() as u64);
    Ok(backup)
}

/// Put replaced generated files back from their verified backup, for a step
/// that did not move after all. A file is put back only while it still holds
/// its committed content at `from` (what the replacement wrote); one changed
/// since is left alone and reported. Returns a note for the step's message.
pub(crate) fn restore_generated_files(
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    replace: &[Replacement],
    backup: &Path,
) -> String {
    let paths = replace
        .iter()
        .map(|replacement| replacement.path.clone())
        .collect::<Vec<_>>();
    let current = checkout.hash_working_files(&paths).unwrap_or_default();
    let mut left = Vec::new();
    for (index, replacement) in replace.iter().enumerate() {
        let untouched = current.get(index).map(String::as_str)
            == checkout.blob_at(from, &replacement.path).as_deref();
        let restored = untouched
            && std::fs::copy(
                backup.join(&replacement.path),
                main_root.join(&replacement.path),
            )
            .is_ok();
        if restored {
            crate::phase_telemetry::add("main_checkout_generated_restored", Duration::ZERO);
        } else {
            left.push(replacement.path.clone());
        }
    }
    if left.is_empty() {
        format!(
            "; the replaced generated files were put back from {}",
            backup.display()
        )
    } else {
        format!(
            "; these replaced generated files were not put back (they changed meanwhile): {}; their backups are in {}",
            left.join(", "),
            backup.display()
        )
    }
}

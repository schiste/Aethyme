//! Restoring one transcript.

use super::*;

/// Decompress `plan.archive` (beneath `archive_root`) back to
/// `plan.original` (beneath `original_root`), verifying the hash, then
/// remove the archive.
///
/// When a newer transcript (a fragment an agent started at the same path
/// after the archive was taken) exists at the original path, the result is
/// the archived content followed by the fragment's lines: written to a
/// temporary file, verified by re-reading it, and atomically put in place
/// of the fragment. The fragment is kept under a backup name until the
/// merged file is published and every byte written to it meanwhile has been
/// carried over; a backup that cannot be reconciled is kept.
///
/// A restore intent is recorded before publishing and cleared after the
/// archive is removed. When the file at the original path already starts
/// with exactly the archive's bytes (a restore that published and stopped
/// before removing the archive), nothing is merged again: only the cleanup
/// is finished.
pub(crate) fn restore_one(
    plan: &RestorePlan,
    archive_root: &Root,
    original_root: &Root,
    index: Option<&Index>,
    now_ms: i64,
) -> Result<Restored, String> {
    let original = plan.original.display();
    let archive = plan.archive.display();
    let (original_dir, original_name) = original_root
        .parent_of(&plan.original, true)
        .map_err(|error| format!("unsafe restore target {original}: {error}"))?;
    let fragment = match original_dir.exists(&original_name) {
        Ok(false) => None,
        Ok(true) => Some(
            original_dir
                .stamp(&original_name)
                .map_err(|error| format!("{original} exists but is not a plain file: {error}"))?,
        ),
        Err(error) => return Err(format!("cannot stat {original}: {error}")),
    };
    let (archive_dir, archive_name) = archive_root
        .parent_of(&plan.archive, false)
        .map_err(|error| format!("unsafe archive path {archive}: {error}"))?;
    let open_archive = || {
        archive_dir
            .open_read(&archive_name)
            .map_err(|error| format!("cannot open {archive}: {error}"))
    };
    let (_, archive_stamp) = open_archive()?;
    let cleanup = |restored: Restored| -> Result<Restored, String> {
        archive_dir
            .unlink_if(&archive_name, archive_stamp)
            .map_err(|error| {
                format!("restored {original} but could not remove {archive}: {error}")
            })?;
        super::super::best_effort(archive_dir.sync());
        if let Some(index) = index {
            index.remove_archive(&plan.original)?;
            index.clear_restore_intent(&plan.original)?;
        }
        Ok(restored)
    };

    if let Some(present) = fragment {
        let (archive_file, _) = open_archive()?;
        let mut unpaced = Pacer::new(None);
        let (archive_len, archive_digest) = digest_compressed(archive_file, &mut unpaced)
            .map_err(|error| format!("cannot decode {archive}: {error}"))?;
        if let Some(expected) = &plan.sha256
            && *expected != archive_digest
        {
            return Err(format!(
                "{archive} decodes to SHA-256 {archive_digest}, the index recorded {expected}; archive kept"
            ));
        }
        if present.len >= archive_len
            && prefix_digest(&original_dir, &original_name, archive_len).as_deref()
                == Some(archive_digest.as_str())
        {
            return cleanup(Restored {
                archive: plan.archive.clone(),
                original: plan.original.clone(),
                bytes: present.len,
                sha256: archive_digest,
                hash_checked: plan.sha256.is_some(),
                merged_fragment_bytes: 0,
                already_restored: true,
                fragment_backup_kept: None,
            });
        }
    }

    let (archive_file, _) = open_archive()?;
    // Keep the fragment reachable under a backup name until the merged file
    // is published and reconciled.
    let backup = match fragment {
        Some(_) => Some(
            original_dir
                .link_unique(&original_name, TEMP_PREFIX, ".fragment")
                .map_err(|error| format!("cannot back up {original}: {error}"))?,
        ),
        None => None,
    };
    if let Some(index) = index
        && let Err(error) = index.record_restore_intent(&plan.original, &plan.archive, now_ms)
    {
        if let Some(backup) = &backup {
            super::super::best_effort(original_dir.unlink(backup));
        }
        return Err(error);
    }
    let result = write_restored(plan, &original_dir, &original_name, archive_file, fragment);
    let backup_kept = match (&backup, fragment) {
        (Some(backup), Some(before)) => {
            let published = result.is_ok();
            reconcile_backup(&original_dir, &original_name, backup, before, published).map(|kept| {
                plan.original
                    .with_file_name(kept.to_string_lossy().into_owned())
            })
        }
        _ => None,
    };
    let mut restored = result?;
    restored.fragment_backup_kept = backup_kept;
    cleanup(restored)
}

//! Writing restored files and removing leftover temporaries.

use super::*;

/// Write the restored transcript (archived content, then any fragment) to
/// a temporary file beside the original, verify it by re-reading it, and
/// publish it: no-clobber when there was no fragment, atomically in place
/// of the fragment otherwise.
pub(super) fn write_restored(
    plan: &RestorePlan,
    original_dir: &Dir,
    original_name: &CString,
    archive_file: File,
    fragment: Option<Stamp>,
) -> Result<Restored, String> {
    let original = plan.original.display();
    let archive = plan.archive.display();
    let temporary = original_dir
        .create_temp(TEMP_PREFIX, TEMP_SUFFIX)
        .map_err(|error| format!("cannot create a temporary file beside {original}: {error}"))?;
    let mut merge = Merge::new(&temporary.file);
    let decoder = zstd::stream::read::Decoder::new(archive_file)
        .map_err(|error| format!("cannot decode {archive}: {error}"))?;
    merge
        .copy(decoder, true)
        .map_err(|error| format!("cannot restore {archive}: {error}"))?;
    let archive_digest = hex(&merge.archive_hasher.clone().finalize());
    if let Some(expected) = &plan.sha256
        && *expected != archive_digest
    {
        return Err(format!(
            "{archive} decodes to SHA-256 {archive_digest}, the index recorded {expected}; archive kept"
        ));
    }
    let mut merged_fragment_bytes = 0;
    if let Some(expected) = fragment {
        let (fragment_file, opened) = original_dir
            .open_read(original_name)
            .map_err(|error| format!("cannot read {original}: {error}"))?;
        if opened != expected {
            return Err(format!(
                "{original} changed during the restore; nothing was changed"
            ));
        }
        if expected.len > 0 && merge.last.is_some_and(|byte| byte != b'\n') {
            merge
                .write(b"\n", false)
                .map_err(|error| format!("cannot write beside {original}: {error}"))?;
        }
        // Exactly the bytes stamped: anything appended later is carried
        // over from the backup after publication.
        merge
            .copy(fragment_file.take(expected.len), false)
            .map_err(|error| format!("cannot merge {original}: {error}"))?;
        merged_fragment_bytes = expected.len;
    }
    merge
        .writer
        .flush()
        .map_err(|error| format!("cannot write beside {original}: {error}"))?;
    let total = merge.total;
    let written = hex(&merge.all_hasher.clone().finalize());
    drop(merge);
    // Verify what reached the file, not what was handed to the writer.
    let (reread, _) = original_dir
        .open_read(&temporary.name)
        .map_err(|error| format!("cannot verify the restore of {original}: {error}"))?;
    let mut unpaced = Pacer::new(None);
    let check = digest_reader(reread, &mut unpaced)
        .map_err(|error| format!("cannot verify the restore of {original}: {error}"))?;
    if check != (total, written) {
        return Err(format!(
            "the restore of {original} did not verify; nothing was changed"
        ));
    }
    match fragment {
        None => temporary
            .publish(original_name)
            .map_err(|error| format!("cannot publish {original}: {error}"))?,
        Some(expected) => {
            // Growth is carried over from the backup afterwards; a replaced
            // file is not, so it aborts the merge.
            let same_file = original_dir.stamp(original_name).is_ok_and(|now| {
                now.inode == expected.inode
                    && now.device == expected.device
                    && now.len >= expected.len
            });
            if !same_file {
                return Err(format!(
                    "{original} was replaced during the restore; nothing was changed"
                ));
            }
            temporary
                .publish_replacing(original_name)
                .map_err(|error| format!("cannot publish {original}: {error}"))?;
        }
    }
    Ok(Restored {
        archive: plan.archive.clone(),
        original: plan.original.clone(),
        bytes: total,
        sha256: archive_digest,
        hash_checked: plan.sha256.is_some(),
        merged_fragment_bytes,
        already_restored: false,
        fragment_backup_kept: None,
    })
}

/// Remove leftover temporary files beneath one of `roots`; returns how many.
pub(crate) fn remove_leftover_temps(paths: &[PathBuf], roots: &[&Root]) -> u64 {
    let mut removed = 0;
    for path in paths {
        let Some(root) = roots.iter().find(|root| root.contains(path)) else {
            continue;
        };
        let Ok((directory, name)) = root.parent_of(path, false) else {
            continue;
        };
        if directory.stamp(&name).is_ok() && directory.unlink(&name).is_ok() {
            super::super::best_effort(directory.sync());
            removed += 1;
        }
    }
    removed
}

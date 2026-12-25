//! Listing what the archive holds.

use super::*;

pub(in super::super) fn gc_journal_archive_inventory(
    directory: &Path,
    directory_identity: GcStateDirectoryIdentity,
) -> Result<(usize, u64), BrokerOpError> {
    if gc_state_directory_identity(directory)? != directory_identity {
        return Err(gc_archive_refusal(
            "journal archive directory identity changed during inventory",
        ));
    }
    let entries = std::fs::read_dir(directory).map_err(|source| gc_io(directory, source))?;
    let mut count = 0_usize;
    let mut bytes = 0_u64;
    let mut entries_seen = 0_usize;
    for entry in entries {
        let entry = entry.map_err(|source| gc_io(directory, source))?;
        entries_seen = entries_seen.saturating_add(1);
        if !gc_journal_archive_directory_scan_has_budget(entries_seen) {
            return Err(gc_archive_refusal(
                "journal archive directory has too many entries to inspect safely",
            ));
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(gc_archive_refusal(
                "journal archive directory contains a non-UTF-8 entry",
            ));
        };
        let Some(expected_digest) = gc_journal_archive_digest(name) else {
            return Err(gc_archive_refusal(format!(
                "journal archive directory contains an unrecognized entry: {name:?}"
            )));
        };
        let Some(snapshot) = read_gc_state_file(&entry.path(), directory, directory_identity)?
        else {
            return Err(gc_archive_refusal(format!(
                "journal archive disappeared during inventory: {name}"
            )));
        };
        let journal: GcJournal = serde_json::from_slice(&snapshot.bytes).map_err(|error| {
            gc_archive_refusal(format!("journal archive {name} is not valid JSON: {error}"))
        })?;
        if !gc_journal_schema_is_revocable(journal.schema_version)
            || !journal.digest.eq_ignore_ascii_case(expected_digest)
        {
            return Err(gc_archive_refusal(format!(
                "journal archive {name} does not match its name or a supported schema"
            )));
        }
        count = count.saturating_add(1);
        bytes = bytes
            .checked_add(snapshot.bytes.len() as u64)
            .ok_or_else(|| gc_archive_refusal("journal archive byte count overflowed"))?;
        if count > GC_JOURNAL_ARCHIVE_MAX_COUNT || bytes > GC_JOURNAL_ARCHIVE_MAX_BYTES {
            return Err(gc_archive_refusal(
                "existing journal archives exceed the configured count or byte budget",
            ));
        }
    }
    if gc_state_directory_identity(directory)? != directory_identity {
        return Err(gc_archive_refusal(
            "journal archive directory identity changed after inventory",
        ));
    }
    Ok((count, bytes))
}

pub(in super::super) fn runtime_path(
    main_root: &Path,
    relative: &str,
) -> Result<PathBuf, BrokerOpError> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        || !relative.starts_with(".aethyme/")
    {
        return Err(BrokerOpError::InvalidGcJournal {
            reason: format!("unsafe runtime path {relative:?}"),
        });
    }
    Ok(main_root.join(path))
}

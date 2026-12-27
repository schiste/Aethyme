//! Removing temporaries left in the archive.

use super::*;

/// Explicitly retire only the private random temporary names emitted by
/// `with_synced_temporary` for this exact archive. A temporary file was never
/// published as an archive, so deleting it cannot revoke a journal; the
/// active journal remains available for a fresh `abandon` retry.
pub(in super::super) fn remove_gc_journal_archive_temporaries(
    directory: &Path,
    directory_identity: GcStateDirectoryIdentity,
    archive_name: &str,
    confirmed_digest: &str,
) -> Result<u64, BrokerOpError> {
    struct TemporarySnapshot {
        path: PathBuf,
        identity: GcStateFileIdentity,
        bytes: Vec<u8>,
    }

    if gc_state_directory_identity(directory)? != directory_identity {
        return Err(gc_archive_refusal(
            "journal archive directory identity changed before temporary-file inspection",
        ));
    }
    let mut temporaries = Vec::new();
    let mut bytes_total = 0_u64;
    let mut entries_seen = 0_usize;
    for entry in std::fs::read_dir(directory).map_err(|source| gc_io(directory, source))? {
        let entry = entry.map_err(|source| gc_io(directory, source))?;
        entries_seen = entries_seen.saturating_add(1);
        if !gc_journal_archive_directory_scan_has_budget(entries_seen) {
            return Err(gc_archive_refusal(
                "journal archive directory has too many entries to inspect safely",
            ));
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let temporary_prefix = format!(".{archive_name}-");
        if !name.starts_with(&temporary_prefix) {
            continue;
        }
        if !gc_journal_archive_temporary_name(name, archive_name) {
            return Err(gc_archive_refusal(format!(
                "journal archive directory contains an unrecognized temporary entry: {name:?}"
            )));
        }
        if temporaries.len() >= GC_JOURNAL_ARCHIVE_MAX_COUNT {
            return Err(gc_archive_refusal(
                "too many matching temporary archive files to retire safely",
            ));
        }
        let path = entry.path();
        let Some(snapshot) = read_gc_state_file(&path, directory, directory_identity)? else {
            return Err(gc_archive_refusal(format!(
                "temporary archive file disappeared during inspection: {name}"
            )));
        };
        bytes_total = bytes_total
            .checked_add(snapshot.bytes.len() as u64)
            .ok_or_else(|| gc_archive_refusal("temporary archive byte count overflowed"))?;
        if bytes_total > GC_JOURNAL_ARCHIVE_MAX_BYTES {
            return Err(gc_archive_refusal(
                "matching temporary archive files exceed the configured byte budget",
            ));
        }
        // A fully written temp must carry the digest encoded by its exact
        // archive name. A truncated temp from a crash may not parse yet.
        if let Ok(journal) = serde_json::from_slice::<GcJournal>(&snapshot.bytes)
            && (!gc_journal_schema_is_revocable(journal.schema_version)
                || !journal.digest.eq_ignore_ascii_case(confirmed_digest))
        {
            return Err(gc_archive_refusal(format!(
                "temporary archive file {name} contains a different journal"
            )));
        }
        temporaries.push(TemporarySnapshot {
            path,
            identity: snapshot.identity,
            bytes: snapshot.bytes,
        });
    }
    if gc_state_directory_identity(directory)? != directory_identity {
        return Err(gc_archive_refusal(
            "journal archive directory identity changed after temporary-file inspection",
        ));
    }

    for temporary in &temporaries {
        let Some(current) = read_gc_state_file(&temporary.path, directory, directory_identity)?
        else {
            return Err(gc_archive_refusal(
                "temporary archive file disappeared before it could be retired",
            ));
        };
        if current.identity != temporary.identity || current.bytes != temporary.bytes {
            return Err(gc_archive_refusal(
                "temporary archive file changed before it could be retired",
            ));
        }
    }
    for temporary in &temporaries {
        std::fs::remove_file(&temporary.path).map_err(|source| gc_io(&temporary.path, source))?;
    }
    if !temporaries.is_empty() {
        sync_gc_state_directory(directory, directory_identity)?;
    }
    Ok(bytes_total)
}

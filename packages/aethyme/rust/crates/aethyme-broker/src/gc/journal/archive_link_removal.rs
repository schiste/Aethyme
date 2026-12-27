//! Removing the link an interrupted archive left behind.

use super::*;

#[cfg(unix)]
pub(in super::super) fn remove_interrupted_gc_archive_link(
    parent: &Path,
    parent_identity: GcStateDirectoryIdentity,
    archive_path: &Path,
    archive_identity: GcStateFileIdentity,
    expected_bytes: &[u8],
) -> Result<(), BrokerOpError> {
    let file_name = archive_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| gc_archive_refusal("archive filename is not valid UTF-8"))?;
    let temporary_prefix = format!(".{file_name}-");
    let mut temporary_path = None;
    let mut entries_seen = 0_usize;
    for entry in std::fs::read_dir(parent).map_err(|source| gc_io(parent, source))? {
        let entry = entry.map_err(|source| gc_io(parent, source))?;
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
        if !name.starts_with(&temporary_prefix) {
            continue;
        }
        let Some(snapshot) =
            read_gc_state_file_with_link_limit(&entry.path(), parent, parent_identity, 2)?
        else {
            return Err(gc_archive_refusal(
                "interrupted archive publication link disappeared during recovery",
            ));
        };
        if snapshot.identity != archive_identity || snapshot.bytes != expected_bytes {
            return Err(gc_archive_refusal(
                "archive temporary entry does not match the durable archive file",
            ));
        }
        if temporary_path.replace(entry.path()).is_some() {
            return Err(gc_archive_refusal(
                "multiple temporary links match the interrupted archive publication",
            ));
        }
    }
    let Some(temporary_path) = temporary_path else {
        return Err(gc_archive_refusal(
            "durable archive has an unexpected hard link; refusing to clear the active journal",
        ));
    };
    std::fs::remove_file(&temporary_path).map_err(|source| gc_io(&temporary_path, source))?;
    sync_gc_state_directory(parent, parent_identity)?;
    let Some(archive) = read_gc_state_file(archive_path, parent, parent_identity)? else {
        return Err(gc_archive_refusal(
            "archive disappeared while recovering its temporary link",
        ));
    };
    if archive.identity != archive_identity || archive.bytes != expected_bytes {
        return Err(gc_archive_refusal(
            "archive changed while recovering its temporary link",
        ));
    }
    archive
        .file
        .sync_all()
        .map_err(|source| gc_io(archive_path, source))?;
    sync_gc_state_directory(parent, parent_identity)
}

#[cfg(not(unix))]
pub(in super::super) fn remove_interrupted_gc_archive_link(
    _parent: &Path,
    _parent_identity: GcStateDirectoryIdentity,
    _archive_path: &Path,
    _archive_identity: GcStateFileIdentity,
    _expected_bytes: &[u8],
) -> Result<(), BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}

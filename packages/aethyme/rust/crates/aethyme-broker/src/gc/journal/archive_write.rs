//! Writing a journal into the archive.

use super::*;

#[cfg(unix)]
pub(in super::super) fn archive_gc_journal_bytes(
    parent: &Path,
    parent_identity: GcStateDirectoryIdentity,
    archive_path: &Path,
    bytes: &[u8],
) -> Result<(), BrokerOpError> {
    use std::os::unix::fs::MetadataExt;

    if let Some(existing) =
        read_gc_state_file_with_link_limit(archive_path, parent, parent_identity, 2)?
    {
        if existing.bytes != bytes {
            return Err(gc_archive_refusal(format!(
                "archive path already contains different bytes: {}",
                archive_path.display()
            )));
        }
        let links = existing
            .file
            .metadata()
            .map_err(|source| gc_io(archive_path, source))?
            .nlink();
        let identity = existing.identity;
        if links == 2 {
            drop(existing);
            remove_interrupted_gc_archive_link(
                parent,
                parent_identity,
                archive_path,
                identity,
                bytes,
            )?;
        } else if links == 1 {
            existing
                .file
                .sync_all()
                .map_err(|source| gc_io(archive_path, source))?;
            sync_gc_state_directory(parent, parent_identity)?;
        } else {
            return Err(gc_archive_refusal(
                "archive has an unexpected number of hard links",
            ));
        }
        return Ok(());
    }

    let (archive_count, archive_bytes) = gc_journal_archive_inventory(parent, parent_identity)?;
    if !gc_journal_archive_budget_admits(archive_count, archive_bytes, bytes.len() as u64) {
        return Err(gc_archive_refusal(format!(
            "journal archive budget is full ({} files / {} bytes); inspect an older archive and retire it with `aethyme broker gc forget-abandoned --confirm <archived-plan-digest>`",
            GC_JOURNAL_ARCHIVE_MAX_COUNT, GC_JOURNAL_ARCHIVE_MAX_BYTES
        )));
    }

    let publish = crate::atomic_file::with_synced_temporary(archive_path, bytes, |temporary| {
        if gc_state_directory_identity(parent).ok() != Some(parent_identity) {
            return Err(std::io::Error::other(
                "GC state directory identity changed before archive publication",
            ));
        }
        std::fs::hard_link(temporary, archive_path)
    });
    match publish {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let Some(existing) =
                read_gc_state_file_with_link_limit(archive_path, parent, parent_identity, 2)?
            else {
                return Err(gc_archive_refusal(
                    "archive path appeared and disappeared during publication",
                ));
            };
            if existing.bytes != bytes {
                return Err(gc_archive_refusal(format!(
                    "archive path already contains different bytes: {}",
                    archive_path.display()
                )));
            }
            let links = existing
                .file
                .metadata()
                .map_err(|source| gc_io(archive_path, source))?
                .nlink();
            let identity = existing.identity;
            if links == 2 {
                drop(existing);
                remove_interrupted_gc_archive_link(
                    parent,
                    parent_identity,
                    archive_path,
                    identity,
                    bytes,
                )?;
            } else if links == 1 {
                existing
                    .file
                    .sync_all()
                    .map_err(|source| gc_io(archive_path, source))?;
            } else {
                return Err(gc_archive_refusal(
                    "archive has an unexpected number of hard links",
                ));
            }
        }
        Err(source) => return Err(gc_io(archive_path, source)),
    }

    sync_gc_state_directory(parent, parent_identity)?;
    let Some(archived) = read_gc_state_file(archive_path, parent, parent_identity)? else {
        return Err(gc_archive_refusal(
            "archive disappeared before its durable readback",
        ));
    };
    if archived.bytes != bytes {
        return Err(gc_archive_refusal(
            "archive readback did not match the pending journal bytes",
        ));
    }
    archived
        .file
        .sync_all()
        .map_err(|source| gc_io(archive_path, source))?;
    sync_gc_state_directory(parent, parent_identity)
}

#[cfg(not(unix))]
pub(in super::super) fn archive_gc_journal_bytes(
    _parent: &Path,
    _parent_identity: GcStateDirectoryIdentity,
    _archive_path: &Path,
    _bytes: &[u8],
) -> Result<(), BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}

pub(in super::super) fn gc_journal_archive_digest(name: &str) -> Option<&str> {
    let digest = name
        .strip_prefix(GC_JOURNAL_ARCHIVE_PREFIX)?
        .strip_suffix(GC_JOURNAL_ARCHIVE_SUFFIX)?;
    (digest.len() == 64
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        && digest.bytes().all(|byte| !byte.is_ascii_uppercase()))
    .then_some(digest)
}

pub(in super::super) fn gc_journal_archive_temporary_name(name: &str, archive_name: &str) -> bool {
    let Some(suffix) = name
        .strip_prefix('.')
        .and_then(|name| name.strip_prefix(archive_name))
        .and_then(|name| name.strip_prefix('-'))
    else {
        return false;
    };
    (6..=64).contains(&suffix.len()) && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

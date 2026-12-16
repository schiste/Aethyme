//! A persistent map from Git blob ID to content digest, so a capture does not
//! read and hash again a blob an earlier capture already verified.
//!
//! A Git object ID names its bytes, so the SHA-256 of a blob never changes
//! while its ID does not. A row is written only after a capture read the
//! source, checked it against its Git ID and published (or found) the
//! content object. A later capture trusts a row only while that object is
//! still present and intact (its bytes are hashed, and its age refreshed so
//! reclamation's grace period sees the use); a missing object (reclaimed)
//! drops the row and takes the normal read path, a damaged one is an error as
//! on the read path. The cache never decides a digest the
//! read path would not have: it only skips re-deriving one.
//!
//! Spans: `collaboration_archive_blob_cache_lookup` (one per entry looked
//! up), `collaboration_archive_blob_cache_write` (one per capture that
//! learned blobs); counters `collaboration_archive_blob_cached` (hits) and
//! `collaboration_archive_blob_cache_stale` (rows dropped).

use std::time::Duration;

use rusqlite::{OptionalExtension, params};

use super::{
    ArchiveError, CollaborationStore, ObjectDigest, ObjectFormat, hash_file, object_path,
    parse_digest, touch,
};

/// The cached content digest and size of `oid`, when its content object is
/// still present and intact ([`present`]). A damaged object is an error, as
/// on the read path; a missing one is a miss. A cache that cannot be read is
/// a miss: it is an optimization.
pub(super) fn lookup(
    store: &mut CollaborationStore,
    format: ObjectFormat,
    oid: &str,
) -> Result<Option<([u8; 32], u64)>, ArchiveError> {
    let _span = crate::phase_telemetry::span("collaboration_archive_blob_cache_lookup");
    let row: Option<(String, i64)> = store
        .connection()
        .query_row(
            "SELECT content_sha256, size FROM blob_content_cache
             WHERE object_format = ?1 AND git_oid = ?2",
            params![format.name(), oid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((hex, size)) = row else {
        return Ok(None);
    };
    let digest = parse_digest(&hex);
    if let (Some(digest), Ok(size)) = (digest, u64::try_from(size))
        && present(store, digest)?
    {
        crate::phase_telemetry::add("collaboration_archive_blob_cached", Duration::ZERO);
        return Ok(Some((digest.0, size)));
    }
    crate::phase_telemetry::add("collaboration_archive_blob_cache_stale", Duration::ZERO);
    crate::warn_unrecorded(
        "drop a stale blob digest cache row",
        store.connection().execute(
            "DELETE FROM blob_content_cache WHERE object_format = ?1 AND git_oid = ?2",
            params![format.name(), oid],
        ),
    );
    Ok(None)
}

/// Whether the content object `digest` is present and intact; its age is
/// refreshed as for any reused object. Unlike reusing an object a capture
/// just met, it does not flush the object's directory again: a row exists
/// only after the capture that wrote it did (publishing or reusing syncs it),
/// and that flush is the expensive step (a full sync per object, about
/// 7 ms each, was most of a 3,800 blob capture).
fn present(store: &CollaborationStore, digest: ObjectDigest) -> Result<bool, ArchiveError> {
    let target = object_path(store, &digest);
    match hash_file(&target) {
        Ok(found) if found == digest => touch(&target).map(|()| true),
        Ok(_) => Err(ArchiveError::CorruptObject {
            digest: digest.hex(),
        }),
        Err(ArchiveError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// Remember `learned` (Git ID, content digest, size) in one transaction.
/// Called only for blobs this capture verified and published.
pub(super) fn remember(
    store: &mut CollaborationStore,
    format: ObjectFormat,
    learned: &[(String, [u8; 32], u64)],
) {
    if learned.is_empty() {
        return;
    }
    let _span = crate::phase_telemetry::span("collaboration_archive_blob_cache_write");
    let written = (|| -> rusqlite::Result<()> {
        let transaction = store.connection().transaction()?;
        {
            let mut insert = transaction.prepare(
                "INSERT OR REPLACE INTO blob_content_cache
                     (object_format, git_oid, content_sha256, size)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (oid, content, size) in learned {
                insert.execute(params![
                    format.name(),
                    oid,
                    ObjectDigest(*content).hex(),
                    i64::try_from(*size).unwrap_or(i64::MAX),
                ])?;
            }
        }
        transaction.commit()
    })();
    crate::warn_unrecorded("remember blob digests", written);
}

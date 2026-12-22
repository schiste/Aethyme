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
//! Spans: `collaboration_archive_blob_cache_lookup` (one per capture) and
//! inside it `collaboration_archive_blob_cache_verify` (hashing the objects),
//! `collaboration_archive_blob_cache_write` (one per capture that
//! learned blobs); counters `collaboration_archive_blob_cached` (hits) and
//! `collaboration_archive_blob_cache_stale` (rows dropped).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::params;

use super::{
    ArchiveError, CollaborationStore, ObjectDigest, ObjectFormat, hash_file, object_path,
    parse_digest, touch,
};

/// Content objects each worker must have before another worker is worth it.
const OBJECTS_PER_WORKER: usize = 64;
/// Most workers one capture uses, so that it leaves the machine usable.
const MAX_WORKERS: usize = 4;

/// Blobs whose content digest and size are known, by Git ID.
pub(super) type KnownBlobs = HashMap<String, ([u8; 32], u64)>;

/// One cache row whose content object has still to be checked.
struct Row {
    oid: String,
    digest: ObjectDigest,
    size: u64,
    path: PathBuf,
}

/// The blobs of `oids` with a cached digest whose content object is still
/// present and intact ([`present`]). A damaged object is an error, as on the
/// read path; a missing one is a miss and loses its row. A cache that cannot
/// be read is a miss: it is an optimization.
///
/// Every object is still read and hashed. That is nearly all of the time, so
/// a few workers share it; the database is used only by the calling thread.
pub(super) fn lookup(
    store: &mut CollaborationStore,
    format: ObjectFormat,
    oids: &BTreeSet<&str>,
) -> Result<KnownBlobs, ArchiveError> {
    let _span = crate::phase_telemetry::span("collaboration_archive_blob_cache_lookup");
    let mut stale = Vec::new();
    let rows = rows(store, format, oids, &mut stale);
    let checked = {
        let _span = crate::phase_telemetry::span("collaboration_archive_blob_cache_verify");
        check(&rows)
    };
    let mut known = KnownBlobs::with_capacity(rows.len());
    for (row, present) in rows.into_iter().zip(checked) {
        if present? {
            known.insert(row.oid, (row.digest.0, row.size));
        } else {
            stale.push(row.oid);
        }
    }
    for _ in &known {
        crate::phase_telemetry::add("collaboration_archive_blob_cached", Duration::ZERO);
    }
    for oid in stale {
        crate::phase_telemetry::add("collaboration_archive_blob_cache_stale", Duration::ZERO);
        crate::warn_unrecorded(
            "drop a stale blob digest cache row",
            store.connection().execute(
                "DELETE FROM blob_content_cache WHERE object_format = ?1 AND git_oid = ?2",
                params![format.name(), oid],
            ),
        );
    }
    Ok(known)
}

/// The cache rows of `oids`; one that cannot be understood goes to `stale`.
fn rows(
    store: &mut CollaborationStore,
    format: ObjectFormat,
    oids: &BTreeSet<&str>,
    stale: &mut Vec<String>,
) -> Vec<Row> {
    let found: Vec<(String, String, i64)> = {
        let connection = store.connection();
        let Ok(mut select) = connection.prepare(
            "SELECT content_sha256, size FROM blob_content_cache
             WHERE object_format = ?1 AND git_oid = ?2",
        ) else {
            return Vec::new();
        };
        oids.iter()
            .filter_map(|oid| {
                select
                    .query_row(params![format.name(), oid], |row| {
                        Ok(((*oid).to_string(), row.get(0)?, row.get(1)?))
                    })
                    .ok()
            })
            .collect()
    };
    let mut rows = Vec::with_capacity(found.len());
    for (oid, hex, size) in found {
        let (Some(digest), Ok(size)) = (parse_digest(&hex), u64::try_from(size)) else {
            stale.push(oid);
            continue;
        };
        let path = object_path(store, &digest);
        rows.push(Row {
            oid,
            digest,
            size,
            path,
        });
    }
    rows
}

/// [`present`] for every row, in the order of `rows`.
fn check(rows: &[Row]) -> Vec<Result<bool, ArchiveError>> {
    let workers = (rows.len() / OBJECTS_PER_WORKER)
        .min(std::thread::available_parallelism().map_or(1, usize::from))
        .clamp(1, MAX_WORKERS);
    let share = rows.len().div_ceil(workers).max(1);
    let mut shares = rows.chunks(share);
    let first = shares.next().unwrap_or_default();
    std::thread::scope(|scope| {
        let others: Vec<_> = shares
            .map(|share| scope.spawn(move || share.iter().map(present).collect::<Vec<_>>()))
            .collect();
        let mut checked: Vec<_> = first.iter().map(present).collect();
        for other in others {
            match other.join() {
                Ok(results) => checked.extend(results),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        checked
    })
}

/// Whether the content object of `row` is present and intact; its age is
/// refreshed as for any reused object. Unlike reusing an object a capture
/// just met, it does not flush the object's directory again: a row exists
/// only after the capture that wrote it did (publishing or reusing syncs it),
/// and that flush is the expensive step (a full sync per object, about
/// 7 ms each, was most of a 3,800 blob capture).
fn present(row: &Row) -> Result<bool, ArchiveError> {
    match hash_file(&row.path) {
        Ok(found) if found == row.digest => touch(&row.path).map(|()| true),
        Ok(_) => Err(ArchiveError::CorruptObject {
            digest: row.digest.hex(),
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

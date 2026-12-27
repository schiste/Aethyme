//! Recording blobs that were retained.

use super::*;

/// Remember `learned` (Git ID, content digest, size) in one transaction.
/// Called only for blobs this capture verified and published.
pub(in super::super) fn remember(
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

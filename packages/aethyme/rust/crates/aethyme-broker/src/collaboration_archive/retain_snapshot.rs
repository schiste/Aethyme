//! Retaining a source snapshot.

use super::*;

/// [`retain_snapshot`] with a hook run before each blob is read, for tests
/// that make a source disappear or a copy fail part-way.
pub(crate) fn retain_snapshot_with(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
    before_blob: &mut dyn FnMut(usize) -> Result<(), ArchiveError>,
) -> Result<RetainedSnapshot, ArchiveError> {
    let mut before_copy_write = |_: &CommitOid, _: u64| {};
    let mut on_copy_error = |_: &ArchiveError| {};
    retain_snapshot_inner(
        store,
        repo,
        commit,
        before_blob,
        &mut before_copy_write,
        &mut on_copy_error,
        &mut PublishedBlobs::new(),
    )
}

/// Retain one committed snapshot while the caller holds the shared archive
/// barrier. Project binding uses this for its explicit enrollment bootstrap;
/// the lock must cover validation through the transaction that roots the map.
pub(crate) fn retain_snapshot_for_binding(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
    archive_use: &crate::collaboration_gc::ArchiveUse,
) -> Result<RetainedSnapshot, ArchiveError> {
    let path = crate::collaboration_gc::lock_path(store);
    if !archive_use.covers(store) {
        return Err(ArchiveError::Io {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "archive-use guard belongs to a different collaboration store",
            ),
        });
    }
    let mut before_blob = |_: usize| Ok(());
    let mut before_copy_write = |_: &CommitOid, _: u64| {};
    let mut on_copy_error = |_: &ArchiveError| {};
    retain_snapshot_inner(
        store,
        repo,
        commit,
        &mut before_blob,
        &mut before_copy_write,
        &mut on_copy_error,
        &mut PublishedBlobs::new(),
    )
}

/// Blobs verified against Git and durably published during this capture.
pub(super) type PublishedBlobs = HashMap<String, ([u8; 32], u64)>;

pub(super) fn retain_snapshot_inner(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
    before_blob: &mut dyn FnMut(usize) -> Result<(), ArchiveError>,
    before_copy_write: &mut dyn FnMut(&CommitOid, u64),
    on_copy_error: &mut dyn FnMut(&ArchiveError),
    published: &mut PublishedBlobs,
) -> Result<RetainedSnapshot, ArchiveError> {
    refuse_partial_clone(repo)?;
    let mut reader = ObjectReader::open(repo)?;
    let format = reader.format;
    let tree = commit_entries(repo, &mut reader, commit)?;

    let mut entries = Vec::with_capacity(tree.len());
    let mut content_bytes: u64 = 0;
    // Blobs verified and published by this capture, remembered below.
    let mut learned = Vec::new();
    let unseen = tree
        .iter()
        .map(|entry| entry.oid.as_str())
        .filter(|oid| !published.contains_key(*oid))
        .collect();
    published.extend(blob_cache::lookup(store, format, &unseen)?);
    for (index, entry) in tree.iter().enumerate() {
        before_blob(index)?;
        let (content, size) = if let Some(published_blob) = published.get(&entry.oid) {
            *published_blob
        } else {
            let _span = crate::phase_telemetry::span("collaboration_archive_blob");
            let Some((kind, size)) = reader.request(&entry.oid)? else {
                return Err(ArchiveError::SourceUnavailable {
                    oid: entry.oid.clone(),
                    detail: format!(
                        "blob for {} is missing from the repository",
                        String::from_utf8_lossy(&entry.path)
                    ),
                });
            };
            if kind != "blob" {
                return Err(ArchiveError::SourceMismatch {
                    oid: entry.oid.clone(),
                });
            }
            let mut buffered = Vec::new();
            // Always check the source against its Git ID. Holding a small
            // object until its digest is known avoids a temporary and fsync
            // on a warm archive. Larger bodies still stream directly to disk.
            let buffered_digest = if size <= 64 * 1024 {
                Some(
                    reader
                        .copy_body(&entry.oid, &kind, size, &mut buffered)
                        .inspect_err(&mut *on_copy_error)?,
                )
            } else {
                None
            };
            let content = if let Some(content) = buffered_digest
                && reuse_if_present(store, ObjectDigest(content))?
            {
                crate::phase_telemetry::add(
                    "collaboration_archive_blob_reused",
                    std::time::Duration::ZERO,
                );
                content
            } else {
                let mut temporary = new_temporary(store)?;
                before_copy_write(commit, size);
                let content = match buffered_digest {
                    Some(content) => temporary
                        .write_all(&buffered)
                        .map(|()| content)
                        .map_err(|source| io(temporary.path(), source)),
                    None => reader.copy_body(&entry.oid, &kind, size, temporary.as_file_mut()),
                }
                .inspect_err(&mut *on_copy_error)?;
                temporary
                    .as_file()
                    .sync_all()
                    .map_err(|source| io(temporary.path(), source))
                    .inspect_err(&mut *on_copy_error)?;
                publish(store, temporary, ObjectDigest(content))?;
                content
            };
            published.insert(entry.oid.clone(), (content, size));
            learned.push((entry.oid.clone(), content, size));
            (content, size)
        };
        content_bytes += size;
        entries.push(SourceEntry::from_content_digest(
            entry.path.clone(),
            EntryKind::from_git_mode(&entry.mode).expect("checked above"),
            content,
        ));
    }
    drop(reader);
    blob_cache::remember(store, format, &learned);

    let snapshot = SourceSnapshot::new(entries)?;
    let snapshot_id = snapshot.id();
    let manifest = put_object(store, &snapshot.manifest_bytes())?;
    debug_assert_eq!(manifest, ObjectDigest::of_snapshot(&snapshot_id));

    let entry_count = snapshot.entries().len() as u64;
    let (record_bytes, record_id) =
        snapshot_record(&snapshot_id, entry_count, content_bytes, commit, format);
    let record_digest = put_object(store, &record_bytes)?;

    // A snapshot that reclamation removed (#659) keeps its row for the
    // contributions and receipts that name it; retaining it again points the
    // row at this capture's record and clears the marker.
    store.connection().execute(
        "UPDATE retained_snapshots
         SET record_id = ?2, record_sha256 = ?3, commit_oid = ?4
         WHERE snapshot_id = ?1
           AND snapshot_id IN (SELECT snapshot_id FROM reclaimed_snapshots)",
        rusqlite::params![
            snapshot_id.as_str(),
            record_id.as_str(),
            record_digest.hex(),
            commit.as_str(),
        ],
    )?;
    store.connection().execute(
        "DELETE FROM reclaimed_snapshots WHERE snapshot_id = ?1",
        [snapshot_id.as_str()],
    )?;
    store.connection().execute(
        "INSERT OR IGNORE INTO retained_snapshots
             (snapshot_id, record_id, record_sha256, commit_oid, entry_count, content_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            snapshot_id.as_str(),
            record_id.as_str(),
            record_digest.hex(),
            commit.as_str(),
            i64::try_from(entry_count).unwrap_or(i64::MAX),
            i64::try_from(content_bytes).unwrap_or(i64::MAX),
        ],
    )?;
    // A snapshot first retained from another commit keeps that row; the
    // content is the same, which is all the ID promises.
    retained(store, &snapshot_id)?.ok_or_else(|| ArchiveError::NotRetained {
        id: snapshot_id.to_string(),
    })
}

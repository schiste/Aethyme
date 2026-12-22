//! The persistent blob digest cache: a later capture of an unchanged tree
//! reads no blob from Git, and never gets a different digest than the read
//! path gives.

use super::*;
use crate::phase_telemetry::{Recorder, install};

/// How many blobs the fixture repository holds.
const BLOBS: u64 = 5;

/// Rows in the cache table (a macro: this file keeps to four functions).
macro_rules! rows_cached {
    ($store:expr) => {
        $store
            .connection()
            .query_row("SELECT count(*) FROM blob_content_cache", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
}

/// Capture `commit` and count the blobs read from Git and the cache hits.
fn capture(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
) -> (RetainedSnapshot, u64, u64) {
    let recorder = Recorder::default();
    let retained = {
        let _installed = install(recorder.clone());
        retain_snapshot(store, repo, commit).unwrap()
    };
    let (_, counts) = recorder.totals();
    let count = |name: &str| counts.get(name).copied().unwrap_or(0);
    (
        retained,
        count("collaboration_archive_blob"),
        count("collaboration_archive_blob_cached"),
    )
}

#[test]
fn a_second_capture_of_the_same_tree_reads_no_blob_and_names_the_same_snapshot() {
    let source = repo();
    let commit = head(source.path());
    let (_host, mut store) = store();
    let (first, read, cached) = capture(&mut store, source.path(), &commit);
    assert_eq!((read, cached), (BLOBS, 0));
    assert_eq!(rows_cached!(store), BLOBS as i64);
    let (second, read, cached) = capture(&mut store, source.path(), &commit);
    assert_eq!((read, cached), (0, BLOBS));
    assert_eq!(first, second);
    // A store that never saw the tree names the same snapshot.
    let (_other_host, mut other) = self::store();
    let (uncached, read, _) = capture(&mut other, source.path(), &commit);
    assert_eq!(read, BLOBS);
    assert_eq!(uncached.snapshot_id, second.snapshot_id);
    // And so does this store with its cache emptied.
    store
        .connection()
        .execute("DELETE FROM blob_content_cache", [])
        .unwrap();
    let (cleared, read, _) = capture(&mut store, source.path(), &commit);
    assert_eq!(read, BLOBS);
    assert_eq!(cleared.snapshot_id, second.snapshot_id);
}

#[test]
fn a_changed_file_is_read_again_and_the_rest_is_not() {
    let source = repo();
    let (_host, mut store) = store();
    capture(&mut store, source.path(), &head(source.path()));
    write(source.path(), "README.md", b"changed\n");
    git_in(source.path(), &["commit", "-qam", "change a file"]);
    let (_, read, cached) = capture(&mut store, source.path(), &head(source.path()));
    assert_eq!((read, cached), (1, BLOBS - 1));
}

#[test]
fn a_reclaimed_content_object_is_a_miss_whose_row_is_removed() {
    let source = repo();
    let commit = head(source.path());
    let (_host, mut store) = store();
    let (first, _, _) = capture(&mut store, source.path(), &commit);
    let readme = git_in(source.path(), &["rev-parse", "HEAD:README.md"]);
    let hex: String = store
        .connection()
        .query_row(
            "SELECT content_sha256 FROM blob_content_cache WHERE git_oid = ?1",
            [&readme],
            |row| row.get(0),
        )
        .unwrap();
    let object = object_path(&store, &parse_digest(&hex).unwrap());
    std::fs::remove_file(&object).unwrap();
    assert_eq!(
        blob_cache::lookup(
            &mut store,
            ObjectFormat::Sha1,
            &[readme.as_str()].into_iter().collect()
        )
        .unwrap()
        .len(),
        0
    );
    assert_eq!(rows_cached!(store), BLOBS as i64 - 1);
    // The next capture reads that one blob, republishes it and gets the same
    // snapshot.
    let (second, read, cached) = capture(&mut store, source.path(), &commit);
    assert_eq!((read, cached), (1, BLOBS - 1));
    assert_eq!(first, second);
    assert!(object.exists());
    assert_eq!(rows_cached!(store), BLOBS as i64);
}

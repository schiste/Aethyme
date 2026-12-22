//! Checking the archived objects of a capture is shared by several workers:
//! each verdict still belongs to its own blob, and damage in any share fails
//! the capture.

use super::*;

/// Enough blobs that every worker gets a share.
const FILES: usize = 300;

/// A repository of [`FILES`] distinct files, captured once.
fn captured() -> (tempfile::TempDir, tempfile::TempDir, CollaborationStore) {
    let source = tempfile::tempdir().unwrap();
    git_in(source.path(), &["init", "-q", "-b", "main"]);
    for index in 0..FILES {
        let text = format!("file {index}\n");
        write(source.path(), &format!("f{index:03}"), text.as_bytes());
    }
    git_in(source.path(), &["add", "-A"]);
    git_in(source.path(), &["commit", "-qm", "many files"]);
    let (host, mut store) = store();
    retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
    (source, host, store)
}

/// The cached blobs in lookup order, with their content objects.
fn cached(store: &mut CollaborationStore) -> Vec<(String, PathBuf)> {
    let rows: Vec<(String, String)> = {
        let mut select = store
            .connection()
            .prepare("SELECT git_oid, content_sha256 FROM blob_content_cache ORDER BY git_oid")
            .unwrap();
        let rows = select
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    };
    rows.into_iter()
        .map(|(oid, hex)| (oid, object_path(store, &parse_digest(&hex).unwrap())))
        .collect()
}

#[test]
fn each_verdict_belongs_to_its_own_blob_across_workers() {
    let (_source, _host, mut store) = captured();
    let blobs = cached(&mut store);
    assert_eq!(blobs.len(), FILES);
    let gone = [0, 70, 160, FILES - 1];
    for index in gone {
        std::fs::remove_file(&blobs[index].1).unwrap();
    }
    let oids = blobs.iter().map(|(oid, _)| oid.as_str()).collect();
    let known = blob_cache::lookup(&mut store, ObjectFormat::Sha1, &oids).unwrap();
    for (index, (oid, path)) in blobs.iter().enumerate() {
        assert_eq!(known.contains_key(oid), !gone.contains(&index), "{index}");
        if let Some((digest, size)) = known.get(oid) {
            assert_eq!(hash_file(path).unwrap(), ObjectDigest(*digest));
            assert_eq!(std::fs::metadata(path).unwrap().len(), *size);
        }
    }
    assert_eq!(cached(&mut store).len(), FILES - gone.len());
}

#[test]
fn a_damaged_object_in_any_share_fails_the_capture() {
    let (source, _host, mut store) = captured();
    let commit = head(source.path());
    let blobs = cached(&mut store);
    for index in [0, 100, 200, FILES - 1] {
        let path = &blobs[index].1;
        let intact = std::fs::read(path).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::write(path, b"damaged").unwrap();
        let error = retain_snapshot(&mut store, source.path(), &commit).unwrap_err();
        assert!(
            matches!(error, ArchiveError::CorruptObject { .. }),
            "{index}: {error:?}"
        );
        std::fs::write(path, intact).unwrap();
    }
    retain_snapshot(&mut store, source.path(), &commit).unwrap();
}

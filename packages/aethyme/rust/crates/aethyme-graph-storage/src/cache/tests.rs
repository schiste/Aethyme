use super::*;

fn key() -> GraphStoreCacheKey {
    GraphStoreCacheKey {
        source_tree_sha256: "a".repeat(64),
        fragment_manifest_sha256: "b".repeat(64),
        engine_version: "1.2.3".into(),
        engine_protocol_version: 4,
        storage_schema_version: 5,
    }
}

#[test]
fn key_digest_binds_every_compatibility_dimension() {
    let original = key();
    let digest = original.digest().unwrap();
    let mut changed = original.clone();
    changed.storage_schema_version += 1;
    assert_ne!(digest, changed.digest().unwrap());
    changed = original.clone();
    changed.engine_protocol_version += 1;
    assert_ne!(digest, changed.digest().unwrap());
    changed = original.clone();
    changed.engine_version.push_str("-preview");
    assert_ne!(digest, changed.digest().unwrap());
    changed = original.clone();
    changed.fragment_manifest_sha256.replace_range(..1, "c");
    assert_ne!(digest, changed.digest().unwrap());
    changed = original;
    changed.source_tree_sha256.replace_range(..1, "d");
    assert_ne!(digest, changed.digest().unwrap());
}

#[test]
fn cache_detects_artifact_tampering_and_never_returns_it() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.redb");
    std::fs::write(&source, b"verified-store").unwrap();
    let cache = GraphStoreArtifactCache::new(temp.path().join("cache"));
    let entry = cache.acquire(key()).unwrap();
    let stored = entry.store(&source).unwrap();
    assert_eq!(entry.lookup().unwrap().unwrap().sha256, stored.sha256);
    std::fs::write(&stored.path, b"tampered").unwrap();
    assert!(entry.lookup().unwrap().is_none());
}

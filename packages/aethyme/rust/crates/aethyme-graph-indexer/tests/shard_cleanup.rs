//! Parity between an in-place reindex and a clean symbol index.

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};
use aethyme_graph_storage::read_index_shard;
use std::fs;

#[test]
fn the_last_symbol_can_disappear_without_deleting_the_source() {
    for with_revision in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut ctx = IndexerContext::new("example", root.to_path_buf(), "0.1.0").unwrap();
        if with_revision {
            ctx = ctx
                .with_source_revision("0123456789abcdef0123456789abcdef01234567")
                .unwrap()
                .with_source_tree_digest("tree-digest")
                .unwrap();
        }
        let source = root.join("lib.py");
        let index = || index_repo_to_disk(&ctx, &WalkOptions::default()).unwrap();
        fs::write(&source, "def old(): pass\n").unwrap();
        index();
        assert_eq!(
            read_index_shard(root, "lib").unwrap()[0].symbol.as_ref(),
            "old"
        );

        // A second source can own the same synthesized module.
        fs::write(root.join("lib.rs"), "pub fn keep() {}\n").unwrap();
        fs::write(&source, "pass\n").unwrap();
        index();
        let rows = read_index_shard(root, "lib").unwrap();
        assert!(rows.iter().any(|r| r.symbol.as_ref() == "keep"));
        assert!(!rows.iter().any(|r| r.symbol.as_ref() == "old"));

        let unrelated = root.join(".aethyme/graph/_index/notes.ndjson");
        fs::write(&unrelated, "hand-written").unwrap();
        fs::write(root.join("lib.rs"), "// empty\n").unwrap();
        let summary = index();
        assert_eq!(summary.stale_artifacts_removed, 1);
        assert!(!root.join(".aethyme/graph/_index/lib.ndjson").exists());
        assert!(root.join(".aethyme/graph/lib.py.bin").exists());
        assert!(unrelated.exists());
        assert_eq!(index().stale_artifacts_removed, 0);
    }
}

#[test]
fn failed_fragment_removal_preserves_ownership_for_the_next_pass() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let ctx = IndexerContext::new("example", root.to_path_buf(), "0.1.0")
        .unwrap()
        .with_source_revision("0123456789abcdef0123456789abcdef01234567")
        .unwrap()
        .with_source_tree_digest("tree-digest")
        .unwrap();
    let index = || index_repo_to_disk(&ctx, &WalkOptions::default());
    let source = root.join("gone.py");
    fs::write(&source, "def stale(): pass\n").unwrap();
    fs::write(root.join("keep.py"), "def keep(): pass\n").unwrap();
    index().unwrap();

    let graph = root.join(".aethyme/graph");
    let fragment = graph.join("gone.py.bin");
    let prior = fs::read(graph.join("units.ndjson")).unwrap();
    fs::remove_file(source).unwrap();
    fs::remove_file(&fragment).unwrap();
    fs::create_dir(&fragment).unwrap();
    assert!(index().is_err());
    assert!(fragment.is_dir());
    assert_eq!(fs::read(graph.join("units.ndjson")).unwrap(), prior);

    fs::remove_dir(&fragment).unwrap();
    index().unwrap();
    assert!(!graph.join("_index/gone.ndjson").exists());
    assert_eq!(index().unwrap().stale_artifacts_removed, 0);
}

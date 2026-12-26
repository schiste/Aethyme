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

//! Whole-store queries over nested fragments, shards and overlays.

use std::collections::BTreeMap;

use aethyme_graph_schema::{File, Node, NodeKind};
use aethyme_graph_storage::{
    CoverageBucket, CoverageFileStatus, Fragment, FragmentStore, GraphCoverage, OverlayDecodeError,
    OverlayFragment, SymbolRecord, bootstrap_repo, read_overlay_bytes, write_fragment,
    write_index_shard, write_overlay_bytes,
};

fn file(path: &str, language: &str) -> File {
    File::new("repo", path, language, 1, "hash").unwrap()
}

fn store() -> (tempfile::TempDir, FragmentStore) {
    let temp = tempfile::tempdir().unwrap();
    bootstrap_repo(temp.path(), "test").unwrap();
    for (path, language) in [("src/deep/a.py", "python"), ("b.rs", "rust")] {
        let node: Node = file(path, language).into();
        let fragment = Fragment::new(path, vec![node], vec![]).unwrap();
        assert!(fragment.edges().is_empty());
        write_fragment(temp.path(), path, &fragment).unwrap();
    }
    // Committed files beside the fragments are not fragments.
    std::fs::write(temp.path().join(".aethyme/graph/coverage.json"), "{}").unwrap();
    let store = FragmentStore::open(temp.path()).unwrap();
    (temp, store)
}

#[test]
fn nested_fragments_are_listed_by_source_path_and_counted() {
    let (_temp, store) = store();
    assert_eq!(
        store.list_indexed_source_paths().unwrap(),
        ["b.rs", "src/deep/a.py"]
    );
    assert_eq!(
        store.count_nodes_by_kind().unwrap(),
        BTreeMap::from([(NodeKind::File, 2)])
    );
    let languages: Vec<_> = store.list_languages().unwrap().into_iter().collect();
    assert_eq!(languages, ["python", "rust"]);
}

#[test]
fn symbol_hits_from_several_shards_are_ordered_by_module_kind_and_file() {
    let (temp, store) = store();
    let record = |module: &str, path: &str| SymbolRecord {
        module: module.into(),
        symbol: "run".into(),
        kind: NodeKind::File,
        node_id: file(path, "python").id().clone(),
        file: path.into(),
    };
    write_index_shard(
        temp.path(),
        "b",
        &[record("b", "z.py"), record("b", "a.py")],
    )
    .unwrap();
    write_index_shard(temp.path(), "a", &[record("a", "m.py")]).unwrap();
    let hits = store.find_symbols(None, "run", None).unwrap();
    let order: Vec<_> = hits.iter().map(|h| (&*h.module, &*h.file)).collect();
    assert_eq!(order, [("a", "m.py"), ("b", "a.py"), ("b", "z.py")]);
}

#[test]
fn an_overlay_written_through_the_store_reads_back_and_mismatches_say_why() {
    let (_temp, store) = store();
    let overlay = OverlayFragment::new("kind", "v1", 7_u32).unwrap();
    let path = store.write_overlay("kind", &overlay).unwrap();
    assert!(path.ends_with("_overlays/kind.bin"));
    let back: OverlayFragment<u32> = store.read_overlay("kind", "v1").unwrap();
    assert_eq!(*back.payload(), 7);
    let bytes = write_overlay_bytes(&overlay).unwrap();
    let refuse = |kind: &str, version: &str| -> OverlayDecodeError {
        read_overlay_bytes::<u32>(&bytes, kind, version).unwrap_err()
    };
    assert_eq!(
        refuse("kind", "v2").to_string(),
        "OverlayFragment producer_version mismatch: expected \"v2\", found \"v1\". Re-run the \
         producer."
    );
    assert_eq!(
        refuse("other", "v1").to_string(),
        "OverlayFragment kind mismatch: expected \"other\", file contains \"kind\""
    );
}

#[test]
fn majority_languages_stop_once_half_the_code_is_covered() {
    let mut coverage = GraphCoverage::unavailable("v1");
    for (language, files) in [("rust", 6), ("python", 3), ("go", 2)] {
        let mut bucket = CoverageBucket::default();
        for _ in 0..files {
            bucket.observe(CoverageFileStatus::Parsed, 1);
        }
        coverage.by_language.insert(language.into(), bucket);
    }
    let capabilities = coverage.question_capabilities();
    assert_eq!(capabilities.majority_languages, ["rust"]);
    assert_eq!(capabilities.by_language.len(), 3);
    assert!(!capabilities.majority_has_observed_question);
}

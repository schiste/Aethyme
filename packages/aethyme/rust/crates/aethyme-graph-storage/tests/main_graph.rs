//! The main-branch map through its public surface: the generation store's
//! recovery from damage, the codec's closed vocabularies and the queries.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use aethyme_graph_storage::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAIN_GRAPH_SCHEMA_VERSION, MainGraph, MainGraphError,
    MainGraphMeta, MapFile, RawRef, generation_count, publish_generation, reached_rank,
    reason_rank, scope_wide_kind,
};

fn file(path: &str, class: FileClass, lang: Lang, refs: Vec<RawRef>) -> MapFile {
    MapFile {
        path: path.into(),
        class,
        lang,
        oid: [0; 20],
        refs,
    }
}

fn edge(kind: EdgeKind, spec: &str, targets: &[u32]) -> RawRef {
    RawRef {
        kind,
        spec: spec.into(),
        names: Vec::new(),
        targets: targets.to_vec(),
    }
}

fn map(files: Vec<MapFile>) -> ImportMap {
    let mut map = ImportMap::empty();
    assert!(files.windows(2).all(|pair| pair[0].path < pair[1].path));
    map.files = files;
    map
}

fn sha(n: u32) -> String {
    format!("{n:040x}")
}

fn meta(commit: &str) -> MainGraphMeta {
    MainGraphMeta {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        commit: commit.into(),
        tracking_ref: "refs/remotes/origin/main".into(),
        built_at_ms: 0,
        engine_version: "test".into(),
        files: 0,
        parsed_files: 0,
        edges: 0,
        unresolved_local: 0,
        incremental: false,
        base_commit: None,
        files_reparsed: 0,
        incremental_chain: 0,
        last_full_build_ms: 0,
        phases_ms: BTreeMap::new(),
        coverage: BTreeMap::new(),
    }
}

fn published() -> (tempfile::TempDir, MainGraph) {
    let root = tempfile::tempdir().unwrap();
    publish_generation(root.path(), &meta(&sha(1)), &ImportMap::empty()).unwrap();
    let graph = MainGraph::resolve_root(root.path()).unwrap().unwrap();
    (root, graph)
}

#[test]
fn every_edge_kind_class_and_language_survives_the_codec() {
    let kinds = [
        EdgeKind::Import,
        EdgeKind::TypeImport,
        EdgeKind::Dynamic,
        EdgeKind::Mock,
        EdgeKind::Reexport,
        EdgeKind::DocLink,
        EdgeKind::PyLocal,
        EdgeKind::DataRef,
    ];
    let refs = kinds.map(|kind| edge(kind, "./x", &[0])).to_vec();
    let classes = [
        (FileClass::Source, Lang::TypeScript, "typescript"),
        (FileClass::Test, Lang::JavaScript, "javascript"),
        (FileClass::Doc, Lang::Python, "python"),
        (FileClass::Config, Lang::Markdown, "markdown"),
        (FileClass::Other, Lang::Unparsed, "unparsed"),
        (FileClass::Source, Lang::Rust, "rust"),
        (FileClass::Source, Lang::Php, "php"),
    ];
    let mut files = Vec::new();
    for (number, (class, lang, name)) in classes.into_iter().enumerate() {
        assert_eq!(lang.as_str(), name);
        files.push(file(&format!("f{number}"), class, lang, refs.clone()));
    }
    let map = map(files);
    assert_eq!(ImportMap::decode(&map.encode().unwrap()).unwrap(), map);
    assert_eq!(map.edge_count(), 7 * 8);
    assert_eq!(map.file_index("f3"), Some(3));
    assert_eq!(map.file_index("f9"), None);
}

#[test]
fn only_local_looking_references_without_a_target_count_as_unresolved() {
    let refs = vec![
        edge(EdgeKind::Import, "./a", &[]),
        edge(EdgeKind::Import, "@/a", &[]),
        edge(EdgeKind::Import, "~/a", &[]),
        edge(EdgeKind::Import, "react", &[]),
        edge(EdgeKind::DataRef, "./data.json", &[]),
        edge(EdgeKind::Import, "./b", &[0]),
    ];
    let map = map(vec![file(
        "a.ts",
        FileClass::Source,
        Lang::TypeScript,
        refs,
    )]);
    assert_eq!(map.unresolved_local_count(), 3);
}

#[test]
fn a_map_listing_a_path_twice_is_not_encoded_or_published() {
    let mut twice = ImportMap::empty();
    let entry = file("a.ts", FileClass::Source, Lang::TypeScript, vec![]);
    twice.files = vec![entry.clone(), entry];
    let error = twice.encode().unwrap_err();
    assert_eq!(
        error.to_string(),
        "main graph format: import map lists a path twice"
    );
    let (root, graph) = published();
    let error = publish_generation(root.path(), &meta(&sha(2)), &twice).unwrap_err();
    assert!(matches!(error, MainGraphError::Format(_)), "{error}");
    // The staging directory is gone and the previous generation still serves.
    let names: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("tmp-"))
        .collect();
    assert!(names.is_empty(), "{names:?}");
    let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
    assert_eq!(current.dir, graph.dir);
}

#[test]
fn a_commit_that_is_not_an_object_id_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let error = publish_generation(root.path(), &meta("HEAD"), &ImportMap::empty()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "main graph format: commit \"HEAD\" is not a 40-hex object id"
    );
    assert_eq!(generation_count(root.path()), 0);
    assert_eq!(generation_count(&root.path().join("absent")), 0);
}

#[test]
fn damaged_metadata_reads_as_no_graph_and_unreadable_state_as_an_error() {
    let (root, graph) = published();
    let resolve = || MainGraph::resolve_root(root.path());
    let meta_path = graph.dir.join("meta.json");
    fs::write(&meta_path, "{").unwrap();
    assert!(resolve().unwrap().is_none());
    let mut other = meta(&sha(1));
    other.schema = MAIN_GRAPH_SCHEMA_VERSION + 1;
    fs::write(&meta_path, serde_json::to_vec(&other).unwrap()).unwrap();
    assert!(resolve().unwrap().is_none());
    fs::remove_file(&meta_path).unwrap();
    assert!(resolve().unwrap().is_none());
    fs::create_dir(&meta_path).unwrap();
    let error = resolve().unwrap_err();
    assert!(matches!(error, MainGraphError::Io { .. }), "{error}");
    assert!(error.to_string().starts_with("main graph I/O at"));

    let current = root.path().join("CURRENT");
    fs::remove_file(&current).unwrap();
    fs::create_dir(&current).unwrap();
    assert!(matches!(resolve(), Err(MainGraphError::Io { .. })));
}

#[test]
fn a_missing_damaged_or_oversized_map_is_an_error() {
    let (root, graph) = published();
    assert!(MainGraph::load_current(root.path()).unwrap().is_some());
    let path = graph.dir.join("imports.bin");
    fs::write(&path, b"nonsense").unwrap();
    assert!(matches!(
        MainGraph::load_current(root.path()),
        Err(MainGraphError::Format(_))
    ));
    fs::File::create(&path)
        .unwrap()
        .set_len(256 * 1024 * 1024 + 1)
        .unwrap();
    let error = graph.import_map().unwrap_err();
    assert!(error.to_string().contains("above the"), "{error}");
    fs::remove_file(&path).unwrap();
    // Every retry finds the same generation without its map.
    let error = MainGraph::load_current(root.path()).unwrap_err();
    let MainGraphError::Io { path, source } = error else {
        panic!("expected an I/O error, got {error}");
    };
    assert_eq!(path, graph.dir);
    assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
    let empty = tempfile::tempdir().unwrap();
    assert!(MainGraph::load_current(empty.path()).unwrap().is_none());
}

fn age(path: &Path) {
    let long_ago = SystemTime::now() - Duration::from_secs(7200);
    fs::File::open(path)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
}

#[test]
fn a_publish_clears_what_dead_builders_left_and_keeps_live_staging() {
    let (root, _) = published();
    let dead_dir = root.path().join("tmp-1-dead");
    let dead_pointer = root.path().join("CURRENT.tmp-1");
    let live = root.path().join("tmp-2-live");
    let unrelated = root.path().join("notes");
    fs::create_dir(&dead_dir).unwrap();
    fs::write(&dead_pointer, "x").unwrap();
    fs::create_dir(&live).unwrap();
    fs::write(&unrelated, "x").unwrap();
    for path in [&dead_dir, &dead_pointer, &unrelated] {
        age(path);
    }
    publish_generation(root.path(), &meta(&sha(2)), &ImportMap::empty()).unwrap();
    assert!(!dead_dir.exists() && !dead_pointer.exists());
    assert!(live.exists() && unrelated.exists());
}

#[test]
fn last_used_is_refreshed_only_when_stale() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("last-used");
    let modified = || fs::metadata(&path).unwrap().modified().unwrap();
    MainGraph::touch_last_used(root.path());
    assert!(path.exists());
    let recent = SystemTime::now() - Duration::from_secs(30);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(recent)
        .unwrap();
    let before = modified();
    MainGraph::touch_last_used(root.path());
    assert_eq!(modified(), before);
    age(&path);
    let stale = modified();
    MainGraph::touch_last_used(root.path());
    assert!(modified() > stale);
    // A root that cannot be written is left alone without failing the reader.
    MainGraph::touch_last_used(&root.path().join("absent"));
    assert!(!root.path().join("absent").exists());
}

#[test]
fn reasons_and_reach_order_nearest_first() {
    let reasons = [
        "direct",
        "data",
        "mock",
        "sibling",
        "barrel",
        "two_hop",
        "transitive",
    ];
    assert_eq!(reasons.map(reason_rank), [0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(["import", "data", "data_2hop"].map(reached_rank), [0, 1, 2]);
}

#[test]
fn every_configuration_family_is_recognised() {
    for (path, kind) in [
        ("npm-shrinkwrap.json", "lockfile"),
        ("yarn.lock", "lockfile"),
        ("bun.lock", "lockfile"),
        ("poetry.lock", "lockfile"),
        ("Pipfile.lock", "lockfile"),
        ("setup.cfg", "python_test_config"),
        ("tox.ini", "python_test_config"),
        ("setup.py", "python_dependencies"),
        ("requirements-dev.txt", "python_dependencies"),
        ("jsconfig.json", "ts_config"),
        (".babelrc", "build_or_test_config"),
        (".mocharc.yml", "build_or_test_config"),
        ("vitest.workspace.ts", "build_or_test_config"),
        ("jest.e2e.workspace.js", "build_or_test_config"),
    ] {
        assert_eq!(scope_wide_kind(path).map(|(k, _)| k), Some(kind), "{path}");
    }
}

fn reasons(hits: &[aethyme_graph_storage::main_graph::RelatedHit]) -> Vec<(&str, &str)> {
    hits.iter()
        .map(|hit| (hit.path.as_str(), hit.reason.as_str()))
        .collect()
}

#[test]
fn mocks_data_reads_and_long_chains_are_told_apart() {
    use EdgeKind::{DataRef, DocLink, Import, Mock};
    let one = |kind, target| vec![edge(kind, "x", &[target])];
    let ts = |path: &str, class, refs| file(path, class, Lang::TypeScript, refs);
    // 0 core.ts, 1 data.test.ts reads core, 2 far.test.ts imports mid,
    // 3 mid.ts imports near, 4 mock.test.ts mocks core, 5 near.ts imports core,
    // 6 notes.md links near (not the target), 7 reader.ts reads core.
    let map = map(vec![
        ts("core.ts", FileClass::Source, vec![]),
        ts("data.test.ts", FileClass::Test, one(DataRef, 0)),
        ts("far.test.ts", FileClass::Test, one(Import, 3)),
        ts("mid.ts", FileClass::Source, one(Import, 5)),
        ts("mock.test.ts", FileClass::Test, one(Mock, 0)),
        ts("near.ts", FileClass::Source, one(Import, 0)),
        ts("notes.md", FileClass::Doc, one(DocLink, 5)),
        ts("reader.ts", FileClass::Source, one(DataRef, 0)),
    ]);
    let query = map.query();
    assert_eq!(query.map().files.len(), 8);
    let related = query.related("core.ts");
    assert_eq!(
        reasons(&related.tests),
        [
            ("mock.test.ts", "mock"),
            ("far.test.ts", "transitive"),
            ("data.test.ts", "data"),
        ]
    );
    assert_eq!(
        reasons(&related.importers),
        [("near.ts", "direct"), ("reader.ts", "data")]
    );
    assert!(related.docs.is_empty());
}

#[test]
fn siblings_pair_by_naming_convention_only_for_code() {
    let py = |path: &str, class| file(path, class, Lang::Python, vec![]);
    let map = map(vec![
        py("Makefile", FileClass::Other),
        py("data.json", FileClass::Config),
        py("guide.md", FileClass::Doc),
        py("pkg/test/x_test.py", FileClass::Test),
        py("pkg/test_x.py", FileClass::Source),
        py("pkg/tests/test_x.py", FileClass::Test),
        py("pkg/x.py", FileClass::Source),
        py("ui/__tests__/w.spec.tsx", FileClass::Test),
        py("ui/w.ts", FileClass::Source),
    ]);
    let query = map.query();
    assert_eq!(
        reasons(&query.related("pkg/x.py").tests),
        [
            ("pkg/test/x_test.py", "sibling"),
            ("pkg/tests/test_x.py", "sibling"),
        ]
    );
    assert_eq!(
        reasons(&query.related("ui/w.ts").tests),
        [("ui/__tests__/w.spec.tsx", "sibling")]
    );
    for path in ["Makefile", "data.json", "guide.md", "pkg/test/x_test.py"] {
        assert!(query.related(path).tests.is_empty(), "{path}");
    }
    // The repository root governs both ecosystems' own tests.
    let scope = query.scope_wide("pyproject.toml").unwrap();
    assert_eq!((scope.scope.as_str(), scope.tests_in_scope), (".", 3));
}

#[test]
fn a_hit_written_without_reach_reads_as_import_reached() {
    let hit: aethyme_graph_storage::main_graph::RelatedHit =
        serde_json::from_str(r#"{"path":"a","reason":"direct"}"#).unwrap();
    assert_eq!(hit.reached, "import");
}

#[test]
fn repeated_edges_and_reexport_chains_list_each_file_once() {
    use EdgeKind::{DocLink, Import, Mock, Reexport};
    let ts = |path: &str, class, refs| file(path, class, Lang::TypeScript, refs);
    // 0 core, 1 barrel re-exports core, 2 test imports and mocks core,
    // 3 test imports the barrel, 4 source imports core twice over, 5 a source
    // that doc-links core, 6 re-exports user, 7 test imports user and relay.
    let map = map(vec![
        ts("core.ts", FileClass::Source, vec![]),
        ts(
            "index.ts",
            FileClass::Source,
            vec![edge(Reexport, "x", &[0])],
        ),
        ts(
            "once.test.ts",
            FileClass::Test,
            vec![edge(Import, "x", &[0]), edge(Mock, "x", &[0])],
        ),
        ts(
            "through.test.ts",
            FileClass::Test,
            vec![edge(Import, "x", &[1])],
        ),
        ts(
            "user.ts",
            FileClass::Source,
            vec![edge(Import, "x", &[0]), edge(Reexport, "y", &[0])],
        ),
        ts("w.ts", FileClass::Source, vec![edge(DocLink, "x", &[0])]),
        ts(
            "x_relay.ts",
            FileClass::Source,
            vec![edge(Reexport, "x", &[4])],
        ),
        ts(
            "z.test.ts",
            FileClass::Test,
            vec![edge(Import, "x", &[4]), edge(Import, "y", &[6])],
        ),
    ]);
    let related = map.query().related("core.ts");
    let tests = reasons(&related.tests);
    assert!(tests.contains(&("through.test.ts", "barrel")), "{tests:?}");
    for path in ["once.test.ts", "z.test.ts"] {
        assert_eq!(
            tests.iter().filter(|(p, _)| *p == path).count(),
            1,
            "{path}"
        );
    }
    let importers = reasons(&related.importers);
    assert_eq!(importers.iter().filter(|(p, _)| *p == "user.ts").count(), 1);
    assert!(importers.iter().all(|(p, _)| *p != "w.ts"), "{importers:?}");
}

#[test]
fn the_search_for_tests_stops_after_its_visit_budget() {
    // One importer of the target, imported by 250 files that 200 files import
    // each: 50,251 files to walk. The test importing the last of them sits past
    // the 50,000-visit budget.
    const MIDS: u32 = 250;
    const LEAVES: u32 = 50_000;
    let import = |target| vec![edge(EdgeKind::Import, "x", &[target])];
    let ts = |path: String, class, refs| file(&path, class, Lang::TypeScript, refs);
    let mut files = vec![
        ts("a".into(), FileClass::Source, vec![]),
        ts("b".into(), FileClass::Source, import(0)),
    ];
    for number in 0..MIDS {
        files.push(ts(format!("bm{number:03}"), FileClass::Source, import(1)));
    }
    for number in 0..LEAVES {
        let mid = 2 + number / (LEAVES / MIDS);
        files.push(ts(format!("c{number:05}"), FileClass::Source, import(mid)));
    }
    let last = 2 + MIDS + LEAVES - 1;
    files.push(ts("d.test".into(), FileClass::Test, import(last)));
    files.push(ts("e.test".into(), FileClass::Test, import(2)));
    let related = map(files).query().related("a");
    assert_eq!(reasons(&related.tests), [("e.test", "transitive")]);
}

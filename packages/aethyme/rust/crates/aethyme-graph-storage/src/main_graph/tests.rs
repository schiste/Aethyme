use std::collections::BTreeMap;
use std::fs;

use super::generations::valid_generation_name;
use super::*;

fn sample_map() -> ImportMap {
    let file = |path: &str, class, refs| MapFile {
        path: path.to_string(),
        class,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs,
    };
    let reference = |kind, spec: &str, target: u32| RawRef {
        kind,
        spec: spec.to_string(),
        names: Vec::new(),
        targets: vec![target],
    };
    // 0 a.ts, 1 a.test.ts, 2 index.ts (barrel of a), 3 page.tsx (imports barrel),
    // 4 page.test.tsx (imports page), 5 notes.md (links a)
    ImportMap {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        config_fingerprint: String::new(),
        config_blobs: Vec::new(),
        files: vec![
            file("src/a.ts", FileClass::Source, vec![]),
            file(
                "src/a.test.ts",
                FileClass::Test,
                vec![reference(EdgeKind::Import, "./a", 0)],
            ),
            file(
                "src/index.ts",
                FileClass::Source,
                vec![reference(EdgeKind::Reexport, "./a", 0)],
            ),
            file(
                "src/page.tsx",
                FileClass::Source,
                vec![reference(EdgeKind::Import, "./index", 2)],
            ),
            file(
                "src/page.test.tsx",
                FileClass::Test,
                vec![reference(EdgeKind::Import, "./page", 3)],
            ),
            file(
                "src/notes.md",
                FileClass::Doc,
                vec![reference(EdgeKind::DocLink, "a.ts", 0)],
            ),
        ],
    }
}

fn sorted(mut map: ImportMap) -> ImportMap {
    map.files.sort_by(|a, b| a.path.cmp(&b.path));
    map
}

#[test]
fn related_follows_barrels_and_finds_tests_and_docs() {
    // Re-index so targets match the sorted order.
    let raw = sample_map();
    let order: Vec<String> = {
        let mut paths: Vec<String> = raw.files.iter().map(|file| file.path.clone()).collect();
        paths.sort();
        paths
    };
    let remap: Vec<u32> = raw
        .files
        .iter()
        .map(|file| order.iter().position(|path| *path == file.path).unwrap() as u32)
        .collect();
    let mut map = raw;
    for file in &mut map.files {
        for reference in &mut file.refs {
            for target in &mut reference.targets {
                *target = remap[*target as usize];
            }
        }
    }
    let map = sorted(map);
    let query = map.query();
    let related = query.related("src/a.ts");
    assert!(related.known);
    let importers: Vec<&str> = related.importers.iter().map(|h| h.path.as_str()).collect();
    assert!(importers.contains(&"src/index.ts"), "{importers:?}");
    assert!(
        importers.contains(&"src/page.tsx"),
        "page must be found through the barrel: {importers:?}"
    );
    let tests: Vec<&str> = related.tests.iter().map(|h| h.path.as_str()).collect();
    assert!(tests.contains(&"src/a.test.ts"));
    assert!(tests.contains(&"src/page.test.tsx"), "{tests:?}");
    assert_eq!(related.docs.len(), 1);
    assert_eq!(related.docs[0].path, "src/notes.md");
    assert!(!query.related("src/missing.ts").known);
}

#[test]
fn decode_rejects_out_of_range_targets_and_other_schemas() {
    let mut map = ImportMap::empty();
    map.files.push(MapFile {
        path: "a.ts".into(),
        class: FileClass::Source,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs: vec![RawRef {
            kind: EdgeKind::Import,
            spec: "./b".into(),
            names: Vec::new(),
            targets: vec![7],
        }],
    });
    assert!(ImportMap::decode(&map.encode().unwrap()).is_err());
    let mut other = ImportMap::empty();
    other.schema = 99;
    assert!(ImportMap::decode(&other.encode().unwrap()).is_err());
}

fn meta(commit: &str) -> MainGraphMeta {
    MainGraphMeta {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        commit: commit.to_string(),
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

fn sha(n: u32) -> String {
    format!("{n:040x}")
}

#[test]
fn publish_keeps_two_generations_and_swaps_current() {
    let root = tempfile::tempdir().unwrap();
    let map = ImportMap::empty();
    for n in 1..=4 {
        publish_generation(root.path(), &meta(&sha(n)), &map).unwrap();
        let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
        assert_eq!(current.meta.commit, sha(n));
        assert!(generation_count(root.path()) <= GENERATIONS_KEPT);
    }
    assert_eq!(generation_count(root.path()), 2);
    assert!(
        MainGraph::resolve_root(root.path())
            .unwrap()
            .unwrap()
            .import_map()
            .is_ok()
    );
}

fn marked_map(path: &str) -> ImportMap {
    let mut map = ImportMap::empty();
    map.files.push(MapFile {
        path: path.into(),
        class: FileClass::Source,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs: Vec::new(),
    });
    map
}

#[test]
fn republishing_a_commit_serves_the_new_bytes_and_leaves_the_old_directory() {
    let root = tempfile::tempdir().unwrap();
    let first = publish_generation(root.path(), &meta(&sha(1)), &marked_map("old.ts")).unwrap();
    let second = publish_generation(root.path(), &meta(&sha(1)), &marked_map("new.ts")).unwrap();
    assert_ne!(first.generation, second.generation);
    assert!(root.path().join(&first.generation).is_dir());
    let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
    assert_eq!(
        current.import_map().unwrap().files[0].path,
        "new.ts",
        "CURRENT names the bytes just written"
    );
    publish_generation(root.path(), &meta(&sha(1)), &marked_map("newer.ts")).unwrap();
    assert_eq!(generation_count(root.path()), 2);
}

#[test]
fn publish_recovers_a_missing_current_for_an_existing_generation() {
    let root = tempfile::tempdir().unwrap();
    publish_generation(root.path(), &meta(&sha(2)), &marked_map("a.ts")).unwrap();
    // A crash between the generation rename and the CURRENT rename.
    fs::remove_file(root.path().join(CURRENT_FILE)).unwrap();
    assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
    publish_generation(root.path(), &meta(&sha(2)), &marked_map("b.ts")).unwrap();
    let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
    assert_eq!(current.meta.commit, sha(2));
    assert_eq!(current.import_map().unwrap().files[0].path, "b.ts");
}

#[test]
fn revision_suffixed_generation_names_are_valid_and_junk_is_not() {
    let good = format!("gen-{}-s1", sha(3));
    assert!(valid_generation_name(&good));
    assert!(valid_generation_name(&format!("{good}-r123")));
    assert!(!valid_generation_name(&format!("{good}-r")));
    assert!(!valid_generation_name(&format!("{good}-rx")));
    assert!(!valid_generation_name(&format!("{good}-x1")));
}

#[test]
fn the_override_directory_is_scoped_to_one_repository() {
    // Process-wide env: this is the only test that sets it.
    let shared = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary that touches this variable, and
    // no other test reads it concurrently.
    unsafe { std::env::set_var(MAIN_GRAPH_DIR_ENV, shared.path()) };
    let root = main_graph_root("abc-123");
    let empty = main_graph_root("");
    // SAFETY: as above.
    unsafe { std::env::remove_var(MAIN_GRAPH_DIR_ENV) };
    assert_eq!(root, Some(shared.path().join("abc-123")));
    assert!(empty.is_none());
}

#[test]
fn malformed_or_missing_current_resolves_to_none() {
    let root = tempfile::tempdir().unwrap();
    assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
    fs::write(root.path().join(CURRENT_FILE), "not-a-generation\n").unwrap();
    assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
    fs::write(
        root.path().join(CURRENT_FILE),
        format!("gen-{}-s1\n", sha(9)),
    )
    .unwrap();
    assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
}

#[test]
fn a_reader_never_sees_a_partial_generation_across_many_swaps() {
    let root = tempfile::tempdir().unwrap();
    let map = ImportMap::empty();
    publish_generation(root.path(), &meta(&sha(1)), &map).unwrap();
    let path = root.path().to_path_buf();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_stop = stop.clone();
    let reader = std::thread::spawn(move || {
        let mut reads = 0_u64;
        while !reader_stop.load(std::sync::atomic::Ordering::Relaxed) {
            if MainGraph::load_current(&path)
                .expect("a resolved generation is complete")
                .is_some()
            {
                reads += 1;
            }
        }
        reads
    });
    for n in 2..400 {
        publish_generation(root.path(), &meta(&sha(n)), &map).unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
    assert_eq!(generation_count(root.path()), 2);
}

#[test]
fn root_requires_a_well_formed_uuid() {
    assert!(main_graph_root("").is_none());
    assert!(main_graph_root("../escape").is_none());
}

fn hub_map(tests: usize) -> ImportMap {
    let file = |path: String, class, refs| MapFile {
        path,
        class,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs,
    };
    let mut files = vec![file("pkg/a/hub.ts".into(), FileClass::Source, vec![])];
    for number in 0..tests {
        // Half sit beside the hub, half far away.
        let path = if number % 2 == 0 {
            format!("pkg/a/t{number:04}.test.ts")
        } else {
            format!("zzz/far/t{number:04}.test.ts")
        };
        files.push(file(
            path,
            FileClass::Test,
            vec![RawRef {
                kind: EdgeKind::Import,
                spec: "hub".into(),
                names: Vec::new(),
                targets: vec![0],
            }],
        ));
    }
    ImportMap {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        config_fingerprint: String::new(),
        config_blobs: Vec::new(),
        files,
    }
}

#[test]
fn a_hub_lists_at_most_the_cap_nearest_first_and_reports_the_total() {
    let mut map = hub_map(1_500);
    map.files.sort_by(|a, b| a.path.cmp(&b.path));
    let related = map.query().related("pkg/a/hub.ts");
    assert_eq!(related.tests_total, 1_500);
    assert_eq!(related.tests.len(), MAX_RELATED_PER_LIST);
    assert!(related.truncated);
    // The 750 files beside the hub come before any distant one.
    assert!(
        related.tests[..750]
            .iter()
            .all(|hit| hit.path.starts_with("pkg/a/")),
        "{:?}",
        &related.tests[..3]
    );
    let under = hub_map(10);
    let small = under.query().related("pkg/a/hub.ts");
    assert!(!small.truncated);
    assert_eq!((small.tests_total, small.tests.len()), (10, 10));
}

#[test]
fn configuration_files_that_govern_a_directory_are_scope_wide() {
    for (path, kind, ecosystem) in [
        ("package.json", "package_manifest", "javascript"),
        ("apps/web/package.json", "package_manifest", "javascript"),
        ("pnpm-lock.yaml", "lockfile", "javascript"),
        ("tsconfig.base.json", "ts_config", "javascript"),
        ("vite.config.ts", "build_or_test_config", "javascript"),
        ("vitest.config.ts", "build_or_test_config", "javascript"),
        (
            "vitest.admin-testing.config.ts",
            "build_or_test_config",
            "javascript",
        ),
        ("jest.config.js", "build_or_test_config", "javascript"),
        ("backend/conftest.py", "python_test_config", "python"),
        ("pytest.ini", "python_test_config", "python"),
        ("pyproject.toml", "python_test_config", "python"),
        ("uv.lock", "lockfile", "python"),
    ] {
        assert_eq!(scope_wide_kind(path), Some((kind, ecosystem)), "{path}");
    }
    for path in [
        "src/vite.ts",
        "config/budgets.json",
        "src/vitest.setup.ts",
        "src/config.ts",
        "docs/package.md",
        "src/viteish.config.ts",
    ] {
        assert_eq!(scope_wide_kind(path), None, "{path}");
    }
}

#[test]
fn a_string_literal_naming_a_manifest_does_not_relate_its_readers() {
    let file = |path: &str, class, refs| MapFile {
        path: path.to_string(),
        class,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs,
    };
    let read = |target: u32| RawRef {
        kind: EdgeKind::DataRef,
        spec: "x".into(),
        names: Vec::new(),
        targets: vec![target],
    };
    let import = |target: u32| RawRef {
        kind: EdgeKind::Import,
        spec: "./reader".into(),
        names: Vec::new(),
        targets: vec![target],
    };
    // Sorted by path: 0 budgets.test.ts (reads the budgets), 1
    // config/budgets.json, 2 manifest.test.ts (reads the manifest), 3
    // package.json, 4 reader.test.ts (imports the reader), 5 reader.ts
    // (reads both).
    let map = ImportMap {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        config_fingerprint: String::new(),
        config_blobs: Vec::new(),
        files: vec![
            file("budgets.test.ts", FileClass::Test, vec![read(1)]),
            file("config/budgets.json", FileClass::Config, vec![]),
            file("manifest.test.ts", FileClass::Test, vec![read(3)]),
            file("package.json", FileClass::Config, vec![]),
            file("reader.test.ts", FileClass::Test, vec![import(5)]),
            file("reader.ts", FileClass::Source, vec![read(1), read(3)]),
        ],
    };
    let query = map.query();
    let budgets = query.related("config/budgets.json");
    let tests: Vec<(&str, &str)> = budgets
        .tests
        .iter()
        .map(|hit| (hit.path.as_str(), hit.reached.as_str()))
        .collect();
    assert_eq!(
        tests,
        [("budgets.test.ts", "data"), ("reader.test.ts", "data_2hop")]
    );
    let manifest = query.related("package.json");
    assert!(manifest.tests.is_empty(), "{:?}", manifest.tests);
    assert!(manifest.importers.is_empty(), "{:?}", manifest.importers);
    assert!(manifest.scope_wide.is_some());
}

#[test]
fn a_wide_reader_ranks_its_two_hop_tests_after_a_narrow_one() {
    let file = |path: &str, class, refs| MapFile {
        path: path.to_string(),
        class,
        lang: Lang::TypeScript,
        oid: [0; 20],
        refs,
    };
    let edge = |kind, target: u32| RawRef {
        kind,
        spec: "x".into(),
        names: Vec::new(),
        targets: vec![target],
    };
    // Sorted by path: 0 a.json .. 3 d.json, 4 narrow.ts (reads a.json),
    // 5 wide.test.ts (imports wide.ts), 6 wide.ts (reads all four), 7
    // zz.test.ts (imports narrow.ts). By path alone wide.test.ts is first.
    let map = ImportMap {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        config_fingerprint: String::new(),
        config_blobs: Vec::new(),
        files: vec![
            file("a.json", FileClass::Config, vec![]),
            file("b.json", FileClass::Config, vec![]),
            file("c.json", FileClass::Config, vec![]),
            file("d.json", FileClass::Config, vec![]),
            file(
                "narrow.ts",
                FileClass::Source,
                vec![edge(EdgeKind::DataRef, 0)],
            ),
            file(
                "wide.test.ts",
                FileClass::Test,
                vec![edge(EdgeKind::Import, 6)],
            ),
            file(
                "wide.ts",
                FileClass::Source,
                (0..4)
                    .map(|target| edge(EdgeKind::DataRef, target))
                    .collect(),
            ),
            file(
                "zz.test.ts",
                FileClass::Test,
                vec![edge(EdgeKind::Import, 4)],
            ),
        ],
    };
    let related = map.query().related("a.json");
    let tests: Vec<&str> = related.tests.iter().map(|hit| hit.path.as_str()).collect();
    assert_eq!(tests, ["zz.test.ts", "wide.test.ts"]);
}

#[test]
fn a_scope_wide_file_reports_its_directory_and_how_many_tests_it_governs() {
    let mut map = hub_map(6);
    map.files.push(MapFile {
        path: "pkg/a/package.json".into(),
        class: FileClass::Config,
        lang: Lang::Unparsed,
        oid: [0; 20],
        refs: Vec::new(),
    });
    map.files.sort_by(|a, b| a.path.cmp(&b.path));
    let related = map.query().related("pkg/a/package.json");
    let scope = related.scope_wide.expect("package.json is scope-wide");
    assert_eq!(scope.scope, "pkg/a");
    assert_eq!(scope.kind, "package_manifest");
    assert_eq!(scope.tests_in_scope, 3);
    assert!(
        related.tests.is_empty(),
        "the governed tests are not listed"
    );
    assert!(map.query().related("pkg/a/hub.ts").scope_wide.is_none());
}

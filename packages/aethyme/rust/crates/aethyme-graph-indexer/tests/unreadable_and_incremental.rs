//! Sources the indexer cannot read or parse are counted as gaps, and a second
//! import map reuses what has not changed.

use std::collections::{BTreeSet, HashMap};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeChange, TreeEntry, affects_resolution, build_import_map,
    is_resolution_config, overlay_import_map,
};
use aethyme_graph_indexer::{
    IndexerContext, SkipReason, WalkOptions, index_repo_to_disk, walk_source_tree,
};

#[test]
fn unreadable_and_unparsable_code_is_partial_coverage() {
    let temp = tempfile::tempdir().unwrap();
    for (path, bytes) in [
        ("good.py", &b"def f():\n    pass\n"[..]),
        ("binary.py", &b"\xff\xfe"[..]),
        ("broken.py", &b"def (:\n"[..]),
        // A document read only for its links is left unlinked, not a gap.
        ("notes.md", &b"\xff"[..]),
    ] {
        std::fs::write(temp.path().join(path), bytes).unwrap();
    }
    let context = IndexerContext::new("gaps", temp.path(), "1").unwrap();
    let summary = index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    let report = &summary.coverage.report;
    assert_eq!(report.files.partial, 2, "{report:?}");
    assert_eq!(report.files.parsed, 1, "{report:?}");
    assert_eq!(report.files.non_code, 1, "{report:?}");
    assert!(!report.safe_to_use);
}

struct Blobs(HashMap<[u8; 20], Vec<u8>>);

impl BlobReader for Blobs {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
        Ok(oids.iter().map(|oid| self.0[oid].clone()).collect())
    }
}

/// A tree whose object ids are the content's digest, as Git's are.
fn tree(files: &[(&str, &str)], blobs: &mut Blobs) -> Vec<TreeEntry> {
    files
        .iter()
        .map(|(path, content)| {
            let mut oid = [0_u8; 20];
            oid.copy_from_slice(&blake3::hash(content.as_bytes()).as_bytes()[..20]);
            blobs.0.insert(oid, content.as_bytes().to_vec());
            TreeEntry {
                path: (*path).to_owned(),
                oid,
                size: content.len() as u64,
            }
        })
        .collect()
}

#[test]
fn a_previous_map_is_reused_until_it_no_longer_applies() {
    let mut blobs = Blobs(HashMap::new());
    let config = "{\n  // line\n  /* block */\n  \"compilerOptions\": {\n    \
                  \"paths\": {\"@/*\": [\"./src/*\",],},\n    \"x\": \"a\\\"//b\",\n  },\n}\n";
    let files = [
        ("tsconfig.json", config),
        ("src/a.ts", "import '@/b';\n"),
        ("src/b.ts", ""),
    ];
    let options = BuildOptions::default();
    let build = |entries, previous, options: &BuildOptions, blobs: &mut Blobs| {
        build_import_map(entries, previous, options, blobs).unwrap()
    };
    let entries = tree(&files, &mut blobs);
    let (first, _) = build(entries.clone(), None, &options, &mut blobs);
    let targets: BTreeSet<u32> = first.files[first.file_index("src/a.ts").unwrap()]
        .refs
        .iter()
        .flat_map(|reference| reference.targets.clone())
        .collect();
    assert_eq!(
        targets,
        BTreeSet::from([first.file_index("src/b.ts").unwrap() as u32])
    );

    let (_, again) = build(entries.clone(), Some(&first), &options, &mut blobs);
    assert!(again.incremental);
    assert_eq!((again.files_reparsed, again.files_reused), (0, 2));
    assert_eq!(again.full_reason, None);

    let forced = BuildOptions {
        force_full: true,
        ..BuildOptions::default()
    };
    let (_, stats) = build(entries.clone(), Some(&first), &forced, &mut blobs);
    assert_eq!(stats.full_reason, Some("forced"));

    let mut old = first.clone();
    old.schema += 1;
    let (_, stats) = build(entries, Some(&old), &options, &mut blobs);
    assert_eq!(stats.full_reason, Some("schema changed"));

    let changed = tree(&[("tsconfig.json", "{}"), files[1], files[2]], &mut blobs);
    let (_, stats) = build(changed, Some(&first), &options, &mut blobs);
    assert_eq!(stats.full_reason, Some("resolution inputs changed"));
}

#[test]
fn configs_and_python_root_markers_change_how_everything_resolves() {
    for path in [
        "a/package.json",
        "Cargo.toml",
        "composer.json",
        "tsconfig.base.json",
        "jsconfig.json",
    ] {
        assert!(is_resolution_config(path), "{path}");
        assert!(affects_resolution(path), "{path}");
    }
    for path in ["manage.py", "x/conftest.py", "pyproject.toml"] {
        assert!(!is_resolution_config(path), "{path}");
        assert!(affects_resolution(path), "{path}");
    }
    assert!(!affects_resolution("src/tsconfig.ts"));
}

#[test]
fn an_overlay_of_many_files_reparses_each_of_them() {
    let mut blobs = Blobs(HashMap::new());
    let (map, _) = build_import_map(
        tree(&[("src/target.ts", "")], &mut blobs),
        None,
        &BuildOptions::default(),
        &mut blobs,
    )
    .unwrap();
    let sources: Vec<(String, String)> = (0..40)
        .map(|index| {
            (
                format!("src/{index}.ts"),
                format!("import './target';\n// {index}\n"),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = sources
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    let changes = tree(&files, &mut blobs)
        .into_iter()
        .map(|entry| TreeChange::Upsert {
            path: entry.path,
            oid: entry.oid,
            size: entry.size,
        })
        .collect();
    let (map, stats) = overlay_import_map(
        map,
        changes,
        &HashMap::new(),
        &BuildOptions::default(),
        &mut blobs,
    )
    .unwrap();
    assert_eq!((stats.added, stats.files_reparsed), (40, 40));
    let target = map.file_index("src/target.ts").unwrap() as u32;
    for (path, _) in &sources {
        let file = &map.files[map.file_index(path).unwrap()];
        assert_eq!(file.refs[0].targets, [target], "{path}");
    }
}

#[test]
fn the_walk_skips_what_it_is_told_to_and_says_why() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("vendored")).unwrap();
    for (path, content) in [
        ("Dockerfile", "FROM x\n"),
        ("Makefile", "a:\n"),
        ("project.godot", ""),
        ("big.py", "x = 1234567890\n"),
        ("LICENSE", ""),
        ("vendored/skipped.py", ""),
    ] {
        std::fs::write(temp.path().join(path), content).unwrap();
    }
    let context = IndexerContext::new("walk", temp.path(), "1").unwrap();
    let options = WalkOptions {
        extra_ignore_dirs: vec!["vendored".into()],
        max_file_size_bytes: Some(10),
    };
    let found = walk_source_tree(&context, &options).unwrap();
    let files: Vec<(&str, &str)> = found
        .files
        .iter()
        .map(|file| (&*file.source_path, &*file.language))
        .collect();
    assert_eq!(
        files,
        [
            ("Dockerfile", "dockerfile"),
            ("Makefile", "makefile"),
            ("project.godot", "other"),
        ]
    );
    let skipped: Vec<(&str, SkipReason)> = found
        .skipped
        .iter()
        .map(|file| (&*file.source_path, file.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            ("LICENSE", SkipReason::UnrecognizedExtension),
            ("big.py", SkipReason::OverSizeLimit),
        ]
    );
}

//! Sources the indexer cannot read or parse are counted as gaps, and a second
//! import map reuses what has not changed.

use std::collections::{BTreeSet, HashMap};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeEntry, affects_resolution, build_import_map, is_resolution_config,
};
use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};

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

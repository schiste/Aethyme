//! TypeScript specifiers reach files through aliases, workspace packages and
//! written extensions, and an overlay re-resolves what a change touches.

use std::collections::{BTreeSet, HashMap};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeChange, TreeEntry, build_import_map, overlay_import_map,
};
use aethyme_graph_storage::main_graph::ImportMap;

#[derive(Default)]
struct Blobs(HashMap<[u8; 20], Vec<u8>>);

impl Blobs {
    fn add(&mut self, content: &str) -> ([u8; 20], u64) {
        let mut oid = [0_u8; 20];
        oid[..8].copy_from_slice(&(self.0.len() as u64 + 1).to_le_bytes());
        self.0.insert(oid, content.as_bytes().to_vec());
        (oid, content.len() as u64)
    }
}

impl BlobReader for Blobs {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
        Ok(oids.iter().map(|oid| self.0[oid].clone()).collect())
    }
}

fn build(files: &[(&str, &str)], blobs: &mut Blobs) -> ImportMap {
    let tree = files
        .iter()
        .map(|(path, content)| {
            let (oid, size) = blobs.add(content);
            TreeEntry {
                path: (*path).to_owned(),
                oid,
                size,
            }
        })
        .collect();
    build_import_map(tree, None, &BuildOptions::default(), blobs)
        .unwrap()
        .0
}

fn reaches(map: &ImportMap, path: &str) -> BTreeSet<String> {
    map.files[map.file_index(path).unwrap()]
        .refs
        .iter()
        .flat_map(|reference| reference.targets.iter())
        .map(|target| map.files[*target as usize].path.clone())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

fn imports(specifiers: &[&str]) -> String {
    specifiers
        .iter()
        .map(|specifier| format!("import '{specifier}';\n"))
        .collect()
}

#[test]
fn aliases_prefer_the_longest_prefix_then_the_base_url() {
    let source = imports(&[
        "@ui/button",
        "@ui/deep/x",
        "exact",
        "lib/util",
        "node:fs",
        "/abs",
    ]);
    let map = build(
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"baseUrl": "src", "paths": {
                    "@ui/*": ["ui/*"], "@ui/deep/*": ["gone/*", "deep/*"],
                    "exact": ["pinned"]}}}"#,
            ),
            ("src/app.ts", &source),
            ("src/ui/button.tsx", ""),
            ("src/deep/x.ts", ""),
            ("src/pinned.ts", ""),
            ("src/lib/util/index.ts", ""),
        ],
        &mut Blobs::default(),
    );
    assert_eq!(
        reaches(&map, "src/app.ts"),
        set(&[
            "src/ui/button.tsx",
            "src/deep/x.ts",
            "src/pinned.ts",
            "src/lib/util/index.ts",
        ])
    );
}

#[test]
fn workspace_packages_resolve_through_exports_entries_and_sources() {
    let source = imports(&[
        "@w/exported",
        "@w/exported/feature/a",
        "@w/built",
        "@w/bare",
        "@w/bare/sub",
        "plain/part",
        "@w",
        "unknown",
    ]);
    let map = build(
        &[
            (
                "packages/exported/package.json",
                r#"{"name": "@w/exported", "exports": {
                    ".": "./main.ts", "./feature/*": "./features/*.ts"}}"#,
            ),
            ("packages/exported/main.ts", ""),
            ("packages/exported/features/a.ts", ""),
            (
                "packages/built/package.json",
                r#"{"name": "@w/built", "types": "./dist/types.d.ts"}"#,
            ),
            ("packages/built/src/types.ts", ""),
            ("packages/bare/package.json", r#"{"name": "@w/bare"}"#),
            ("packages/bare/src/index.ts", ""),
            ("packages/bare/src/sub.ts", ""),
            ("packages/plain/package.json", r#"{"name": "plain"}"#),
            ("packages/plain/part.ts", ""),
            ("app/main.ts", &source),
        ],
        &mut Blobs::default(),
    );
    assert_eq!(
        reaches(&map, "app/main.ts"),
        set(&[
            "packages/exported/main.ts",
            "packages/exported/features/a.ts",
            "packages/built/src/types.ts",
            "packages/bare/src/index.ts",
            "packages/bare/src/sub.ts",
            "packages/plain/part.ts",
        ])
    );
}

#[test]
fn a_written_javascript_extension_reaches_the_typescript_source() {
    let source = imports(&[
        "./a.js",
        "./b.jsx",
        "./c.mjs",
        "./d.cjs",
        "./dir?raw",
        "../up",
    ]);
    let map = build(
        &[
            ("src/app.ts", &source),
            ("src/a.ts", ""),
            ("src/b.tsx", ""),
            ("src/c.mts", ""),
            ("src/d.cts", ""),
            ("src/dir/index.ts", ""),
            ("up.ts", ""),
        ],
        &mut Blobs::default(),
    );
    assert_eq!(
        reaches(&map, "src/app.ts"),
        set(&[
            "src/a.ts",
            "src/b.tsx",
            "src/c.mts",
            "src/d.cts",
            "src/dir/index.ts",
            "up.ts",
        ])
    );
}

#[test]
fn an_overlay_resolves_added_files_and_forgets_deleted_ones() {
    let mut blobs = Blobs::default();
    let map = build(
        &[
            ("src/app.ts", "import './later';\nimport './old';\n"),
            ("src/old.ts", ""),
        ],
        &mut blobs,
    );
    assert_eq!(reaches(&map, "src/app.ts"), set(&["src/old.ts"]));
    let (oid, size) = blobs.add("import './app';\n");
    let changes = vec![
        TreeChange::Delete {
            path: "src/later.ts".into(),
        },
        TreeChange::Upsert {
            path: "src/later.ts".into(),
            oid,
            size,
        },
        TreeChange::Delete {
            path: "src/old.ts".into(),
        },
    ];
    let (map, stats) = overlay_import_map(
        map,
        changes,
        &HashMap::new(),
        &BuildOptions::default(),
        &mut blobs,
    )
    .unwrap();
    assert_eq!(
        (stats.added, stats.deleted, stats.files_reparsed),
        (1, 1, 1)
    );
    assert_eq!(reaches(&map, "src/app.ts"), set(&["src/later.ts"]));
    assert_eq!(reaches(&map, "src/later.ts"), set(&["src/app.ts"]));
    assert!(map.file_index("src/old.ts").is_none());
}

#[test]
fn an_overlay_fails_when_the_reader_drops_a_blob() {
    struct Short;
    impl BlobReader for Short {
        fn read_blobs(&mut self, _: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
            Ok(Vec::new())
        }
    }
    let map = build(&[("src/app.ts", "")], &mut Blobs::default());
    let changes = vec![TreeChange::Upsert {
        path: "src/app.ts".into(),
        oid: [9; 20],
        size: 1,
    }];
    let error = overlay_import_map(
        map,
        changes,
        &HashMap::new(),
        &BuildOptions::default(),
        &mut Short,
    )
    .unwrap_err();
    assert!(error.contains("wrong number of blobs"), "{error}");
}

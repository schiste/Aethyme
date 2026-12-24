//! Which files a Markdown document or a Rust file reaches, and which of its
//! local references find nothing.

use std::collections::{BTreeSet, HashMap};

use aethyme_graph_indexer::import_map::{
    BlobReader, BuildOptions, TreeEntry, UNRESOLVED_LOCAL, build_import_map,
};
use aethyme_graph_storage::main_graph::ImportMap;

struct Blobs(HashMap<[u8; 20], Vec<u8>>);

impl BlobReader for Blobs {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
        Ok(oids.iter().map(|oid| self.0[oid].clone()).collect())
    }
}

fn build(files: &[(&str, &str)]) -> ImportMap {
    let mut blobs = Blobs(HashMap::new());
    let mut tree = Vec::new();
    for (position, (path, content)) in files.iter().enumerate() {
        let mut oid = [0_u8; 20];
        oid[..8].copy_from_slice(&(position as u64).to_le_bytes());
        blobs.0.insert(oid, content.as_bytes().to_vec());
        tree.push(TreeEntry {
            path: (*path).to_owned(),
            oid,
            size: content.len() as u64,
        });
    }
    build_import_map(tree, None, &BuildOptions::default(), &mut blobs)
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

fn flagged(map: &ImportMap, path: &str) -> BTreeSet<String> {
    map.files[map.file_index(path).unwrap()]
        .refs
        .iter()
        .filter(|reference| reference.names.iter().any(|name| name == UNRESOLVED_LOCAL))
        .map(|reference| reference.spec.clone())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

#[test]
fn markdown_links_and_backticked_paths_are_references() {
    let map = build(&[
        (
            "README.md",
            "[a](src/linked.py) [b](<src/angle.py>) [c](#frag) [d](https://host/x.py)\n\
             [e](mailto:a@example.invalid) [f](tel:1) [g]() [h](src/titled.py \"t\")\n\
             `src/quoted.rs` `src/anchored.ts#L1` `two words/x.py` `bare.py`\n\
             `dir/file.bin` `unterminated/x.py\n```\n[i](src/unterminated.py",
        ),
        ("src/linked.py", ""),
        ("src/angle.py", ""),
        ("src/titled.py", ""),
        ("src/quoted.rs", ""),
        ("src/anchored.ts", ""),
        ("src/unterminated.py", ""),
        ("bare.py", ""),
        ("dir/file.bin", ""),
        ("unterminated/x.py", ""),
    ]);
    assert_eq!(
        reaches(&map, "README.md"),
        set(&[
            "src/linked.py",
            "src/angle.py",
            "src/titled.py",
            "src/quoted.rs",
            "src/anchored.ts",
            "src/unterminated.py",
        ])
    );
}

const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\n");

#[test]
fn super_chains_climb_to_the_root_and_no_further() {
    let map = build(&[
        MANIFEST,
        ("src/lib.rs", "mod a;\nmod beta;\n"),
        ("src/beta.rs", "pub fn val() {}\n"),
        ("src/a.rs", "mod b;\n"),
        (
            "src/a/b.rs",
            "use super::super::beta::val;\nuse super::super::super::gone;\n",
        ),
        (
            "src/orphan.rs",
            "use crate::beta::val;\nuse self::nothing;\n",
        ),
    ]);
    assert!(reaches(&map, "src/a/b.rs").contains("src/beta.rs"));
    assert_eq!(
        flagged(&map, "src/a/b.rs"),
        set(&["super::super::super::gone"])
    );
    // A file nothing declares belongs to its package's library.
    assert!(reaches(&map, "src/orphan.rs").contains("src/beta.rs"));
}

#[test]
fn a_glob_brings_its_modules_into_scope() {
    for glob in ["outer::*", "crate::outer::*", "self::outer::*"] {
        let lib = format!("mod outer;\nuse {glob};\nuse inner::val;\n");
        let map = build(&[
            MANIFEST,
            ("src/lib.rs", &lib),
            ("src/outer.rs", "pub mod inner;\n"),
            ("src/outer/inner.rs", "pub fn val() {}\n"),
        ]);
        assert!(
            reaches(&map, "src/lib.rs").contains("src/outer/inner.rs"),
            "{glob}"
        );
    }
    let sibling = build(&[
        MANIFEST,
        ("src/lib.rs", "mod outer;\nmod user;\n"),
        ("src/user.rs", "use super::outer::*;\nuse inner::val;\n"),
        ("src/outer.rs", "pub mod inner;\n"),
        ("src/outer/inner.rs", "pub fn val() {}\n"),
    ]);
    assert!(reaches(&sibling, "src/user.rs").contains("src/outer/inner.rs"));
}

#[test]
fn an_unknown_first_segment_is_flagged_unless_a_glob_could_supply_it() {
    let map = build(&[
        MANIFEST,
        ("src/lib.rs", "mod a;\nmod globbed;\n"),
        (
            "src/a.rs",
            "use mystery::thing;\nuse ::a::local;\nuse std::fmt;\n",
        ),
        (
            "src/globbed.rs",
            "use std::prelude::*;\nuse mystery::thing;\n",
        ),
    ]);
    assert_eq!(
        flagged(&map, "src/a.rs"),
        set(&["mystery::thing", "::a::local"])
    );
    assert_eq!(flagged(&map, "src/globbed.rs"), set(&[]));
}

#[test]
fn php_names_resolve_inside_braced_namespaces_and_group_uses() {
    let map = build(&[
        (
            "composer.json",
            r#"{"autoload": {"psr-4": {"App\\": "src/"}}}"#,
        ),
        (
            "index.php",
            "<?php\nnamespace App\\Web {\n    use App\\{First, Second as Other};\n    \
             new Sibling();\n}\nnamespace {\n    new \\App\\Global_();\n}\n",
        ),
        ("src/First.php", "<?php\nnamespace App;\nclass First {}\n"),
        ("src/Second.php", "<?php\nnamespace App;\nclass Second {}\n"),
        (
            "src/Global_.php",
            "<?php\nnamespace App;\nclass Global_ {}\n",
        ),
        (
            "src/Web/Sibling.php",
            "<?php\nnamespace App\\Web;\nclass Sibling {}\n",
        ),
    ]);
    assert_eq!(
        reaches(&map, "index.php"),
        set(&[
            "src/First.php",
            "src/Second.php",
            "src/Global_.php",
            "src/Web/Sibling.php",
        ])
    );
}

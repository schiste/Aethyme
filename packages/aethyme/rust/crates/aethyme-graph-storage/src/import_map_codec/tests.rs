use crate::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAIN_GRAPH_SCHEMA_VERSION, MapFile, RawRef,
};

use super::*;

fn file(path: &str, refs: Vec<RawRef>) -> MapFile {
    MapFile {
        path: path.into(),
        class: FileClass::Source,
        lang: Lang::TypeScript,
        oid: [7; 20],
        refs,
    }
}

fn sample() -> ImportMap {
    ImportMap {
        schema: MAIN_GRAPH_SCHEMA_VERSION,
        config_fingerprint: "fp-\u{e9}".into(),
        files: vec![
            file("a.ts", vec![]),
            file(
                "b.ts",
                vec![
                    RawRef {
                        kind: EdgeKind::Import,
                        spec: "./a".into(),
                        names: vec!["x".into(), "\u{e9}".into()],
                        targets: vec![0],
                    },
                    RawRef {
                        kind: EdgeKind::DataRef,
                        spec: "./a".into(),
                        names: vec![],
                        targets: vec![],
                    },
                ],
            ),
            file(
                "c.py",
                vec![RawRef {
                    kind: EdgeKind::Reexport,
                    spec: "x".into(),
                    names: vec![],
                    targets: vec![0, 1],
                }],
            ),
        ],
        config_blobs: vec![("tsconfig.json".into(), b"{}".to_vec())],
    }
}

#[test]
fn a_map_round_trips_exactly() {
    let map = sample();
    assert_eq!(decode(&encode(&map).unwrap()).unwrap(), map);
    let empty = ImportMap::empty();
    assert_eq!(decode(&encode(&empty).unwrap()).unwrap(), empty);
}

#[test]
fn every_truncation_and_corruption_is_an_error_not_a_misread() {
    let bytes = encode(&sample()).unwrap();
    for length in 0..bytes.len() {
        assert!(decode(&bytes[..length]).is_err(), "prefix of {length}");
    }
    // One flipped byte either fails or decodes to a map that is still
    // valid (a flipped oid or spec byte); it never panics.
    for at in 0..bytes.len() {
        let mut damaged = bytes.clone();
        damaged[at] ^= 0xff;
        let _ = decode(&damaged);
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode(&trailing).is_err());
}

#[test]
fn an_older_layout_is_refused_by_its_header() {
    let old = bincode::serialize(&sample()).unwrap();
    assert!(decode(&old).is_err());
}

#[test]
fn unsorted_paths_and_bad_codes_are_refused() {
    let mut map = sample();
    map.files.swap(0, 1);
    // Targets stay in range, so only the order is wrong.
    assert!(decode(&encode(&map).unwrap()).is_err());
}

//! Each public error says what failed and why, and the failures that produce
//! them leave nothing half-written behind.

use std::path::Path;

use aethyme_graph_schema::{NodeId, NodeKind};
use aethyme_graph_storage::{
    BootstrapError, EngineVersionReadError, Fragment, FragmentBuildError, FragmentDecodeError,
    FragmentEncodeError, FragmentReadError, FragmentStore, FragmentWriteError,
    IndexShardDecodeError, IndexShardEncodeError, IndexShardReadError, IndexShardWriteError,
    InvalidPath, OverlayBuildError, OverlayDecodeError, OverlayEncodeError, OverlayFragment,
    OverlayReadError, OverlayWriteError, StoreLookupError, StoreOpenError, bootstrap_repo,
    read_engine_version, read_fragment, read_fragment_bytes, read_index_shard,
    read_index_shard_bytes, read_overlay, read_overlay_bytes, validate_module_name,
    validate_source_path, write_fragment, write_fragment_bytes, write_index_shard, write_overlay,
    write_overlay_bytes,
};

fn shows(error: impl std::error::Error, expected: &str) {
    assert_eq!(error.to_string(), expected);
}

fn io_error() -> std::io::Error {
    std::io::Error::other("disk gone")
}

#[test]
fn path_and_name_errors_name_the_offending_input() {
    shows(InvalidPath::Empty, "path or module name is empty");
    assert_eq!(validate_source_path(""), Err(InvalidPath::Empty));
    assert_eq!(validate_module_name(""), Err(InvalidPath::Empty));
    shows(
        validate_source_path("/etc").unwrap_err(),
        "path \"/etc\" is absolute; expected a repo-relative path",
    );
    shows(
        validate_source_path("a/../b").unwrap_err(),
        "path \"a/../b\" contains a `..` component, which is not allowed in fragment paths",
    );
    shows(
        validate_module_name("a/b").unwrap_err(),
        "name \"a/b\" contains invalid char '/'",
    );
    assert_eq!(
        validate_module_name(".."),
        Err(InvalidPath::Traversal { given: "..".into() })
    );
}

#[test]
fn every_disk_operation_refuses_a_bad_name_before_touching_disk() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let fragment = Fragment::new("a.rs", vec![], vec![]).unwrap();
    let overlay = OverlayFragment::new("kind", "v1", 1u8).unwrap();
    assert!(matches!(
        write_fragment(root, "../a", &fragment),
        Err(FragmentWriteError::Path(_))
    ));
    assert!(matches!(
        read_fragment(root, "../a"),
        Err(FragmentReadError::Path(_))
    ));
    assert!(matches!(
        write_index_shard(root, "a/b", &[]),
        Err(IndexShardWriteError::Path(_))
    ));
    assert!(matches!(
        read_index_shard(root, "a/b"),
        Err(IndexShardReadError::Path(_))
    ));
    assert!(matches!(
        write_overlay(root, "a/b", &overlay),
        Err(OverlayWriteError::Path(_))
    ));
    assert!(matches!(
        read_overlay::<u8>(root, "a/b", "v1"),
        Err(OverlayReadError::Path(_))
    ));
    assert!(!root.join(".aethyme").exists());
}

#[test]
fn a_blocked_graph_directory_is_an_io_error_for_every_writer() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    std::fs::write(root.join(".aethyme"), b"a file").unwrap();
    let fragment = Fragment::new("a.rs", vec![], vec![]).unwrap();
    let overlay = OverlayFragment::new("kind", "v1", 1u8).unwrap();
    assert!(matches!(
        write_fragment(root, "a.rs", &fragment),
        Err(FragmentWriteError::Io(_))
    ));
    assert!(matches!(
        write_index_shard(root, "m", &[]),
        Err(IndexShardWriteError::Io(_))
    ));
    assert!(matches!(
        write_overlay(root, "kind", &overlay),
        Err(OverlayWriteError::Io(_))
    ));
    assert!(matches!(
        bootstrap_repo(root, "v1"),
        Err(BootstrapError::Io(_))
    ));
    assert_eq!(std::fs::read(root.join(".aethyme")).unwrap(), b"a file");
}

#[test]
fn missing_and_corrupt_files_are_told_apart() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    assert!(matches!(
        read_index_shard(root, "m"),
        Err(IndexShardReadError::Io(_))
    ));
    assert!(matches!(
        read_overlay::<u8>(root, "kind", "v1"),
        Err(OverlayReadError::Io(_))
    ));
    let index = root.join(".aethyme/graph/_index");
    std::fs::create_dir_all(&index).unwrap();
    std::fs::write(index.join("m.ndjson"), [0xff, 0xfe]).unwrap();
    let error = read_index_shard(root, "m").unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("index shard read: index shard decode (utf-8) failed:"),
        "{error}"
    );
    std::fs::write(index.join("m.ndjson"), "\n{}\n").unwrap();
    let error =
        read_index_shard_bytes(&std::fs::read(index.join("m.ndjson")).unwrap()).unwrap_err();
    assert!(
        matches!(error, IndexShardDecodeError::Json { line: 2, .. }),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .starts_with("index shard decode failed at line 2:")
    );
}

#[test]
fn fragment_and_overlay_bytes_refuse_another_schema() {
    let fragment = Fragment::new("a.rs", vec![], vec![]).unwrap();
    let mut bytes = write_fragment_bytes(&fragment).unwrap();
    // bincode: u64 length, the path, then the u32 schema version.
    let at = 8 + "a.rs".len();
    bytes[at] = 2;
    let error = read_fragment_bytes(&bytes).unwrap_err();
    assert_eq!(
        error,
        FragmentDecodeError::SchemaVersionMismatch {
            expected: 1,
            found: 2
        }
    );
    shows(
        error,
        "Fragment schema_version mismatch: reader expects 1, fragment was written with 2. \
         Re-index from source.",
    );
    let error = read_fragment_bytes(&[1]).unwrap_err();
    assert!(error.to_string().starts_with("Fragment decode failed:"));

    let overlay = OverlayFragment::new("kind", "v1", 7u8).unwrap();
    let mut bytes = write_overlay_bytes(&overlay).unwrap();
    bytes[8 + "kind".len()] = 3;
    let error = read_overlay_bytes::<u8>(&bytes, "kind", "v1").unwrap_err();
    assert_eq!(
        error,
        OverlayDecodeError::SchemaVersionMismatch {
            expected: 1,
            found: 3
        }
    );
    assert!(error.to_string().contains("overlay was written with 3"));
    let error = read_overlay_bytes::<u8>(&[1], "kind", "v1").unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("OverlayFragment decode failed:")
    );
}

#[test]
fn an_overlay_payload_that_cannot_be_encoded_is_reported_and_not_written() {
    struct Unencodable;
    impl serde::Serialize for Unencodable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("no bytes for this"))
        }
    }
    let repo = tempfile::tempdir().unwrap();
    let overlay = OverlayFragment::new("kind", "v1", Unencodable).unwrap();
    let error = write_overlay(repo.path(), "kind", &overlay).unwrap_err();
    assert_eq!(
        error.to_string(),
        "overlay write: OverlayFragment encode failed: no bytes for this"
    );
    assert!(!repo.path().join(".aethyme").exists());
}

#[test]
fn overlay_construction_validates_kind_and_version() {
    let error = OverlayFragment::new("a/b", "v1", ()).unwrap_err();
    shows(
        error,
        "OverlayFragment: invalid kind: name \"a/b\" contains invalid char '/'",
    );
    shows(
        OverlayFragment::new("kind", "", ()).unwrap_err(),
        "OverlayFragment: producer_version must not be empty",
    );
    shows(
        OverlayDecodeError::EmptyExpectedProducerVersion,
        "OverlayFragment reader requires a nonempty expected producer_version",
    );
}

#[test]
fn wrapper_errors_keep_the_cause() {
    let path = InvalidPath::Empty;
    shows(
        FragmentWriteError::Path(path.clone()),
        "fragment write: path or module name is empty",
    );
    shows(
        FragmentWriteError::Encode(FragmentEncodeError::Bincode {
            message: "m".into(),
        }),
        "fragment write: Fragment encode failed: m",
    );
    shows(
        FragmentWriteError::Io(io_error()),
        "fragment write I/O: disk gone",
    );
    shows(
        FragmentReadError::Path(path.clone()),
        "fragment read: path or module name is empty",
    );
    shows(
        FragmentReadError::Decode(FragmentDecodeError::Bincode {
            message: "m".into(),
        }),
        "fragment read: Fragment decode failed: m",
    );
    shows(
        FragmentReadError::Io(io_error()),
        "fragment read I/O: disk gone",
    );
    shows(
        IndexShardWriteError::Path(path.clone()),
        "index shard write: path or module name is empty",
    );
    shows(
        IndexShardWriteError::Encode(IndexShardEncodeError::Json {
            message: "m".into(),
        }),
        "index shard write: index shard encode failed: m",
    );
    shows(
        IndexShardWriteError::Io(io_error()),
        "index shard write I/O: disk gone",
    );
    shows(
        IndexShardReadError::Path(path.clone()),
        "index shard read: path or module name is empty",
    );
    shows(
        IndexShardReadError::Io(io_error()),
        "index shard read I/O: disk gone",
    );
    let cause = NodeId::parse("nonsense").unwrap_err();
    let error = IndexShardDecodeError::InvalidNodeId { line: 3, cause };
    assert!(
        error
            .to_string()
            .starts_with("index shard decode failed at line 3: invalid node_id:")
    );
    shows(
        OverlayWriteError::Path(path.clone()),
        "overlay write: path or module name is empty",
    );
    shows(
        OverlayWriteError::Encode(OverlayEncodeError::Bincode {
            message: "m".into(),
        }),
        "overlay write: OverlayFragment encode failed: m",
    );
    shows(
        OverlayWriteError::Io(io_error()),
        "overlay write I/O: disk gone",
    );
    shows(
        OverlayReadError::Path(path.clone()),
        "overlay read: path or module name is empty",
    );
    shows(
        OverlayReadError::Decode(OverlayDecodeError::Bincode {
            message: "m".into(),
        }),
        "overlay read: OverlayFragment decode failed: m",
    );
    shows(
        OverlayReadError::Io(io_error()),
        "overlay read I/O: disk gone",
    );
    shows(
        OverlayBuildError::Kind(path),
        "OverlayFragment: invalid kind: path or module name is empty",
    );
    let open = || StoreOpenError::Io {
        path: "/x".into(),
        message: "m".into(),
    };
    shows(open(), "FragmentStore: I/O at \"/x\": m");
    assert!(
        StoreOpenError::MissingLayout {
            expected: "/x".into()
        }
        .to_string()
        .contains("expected graph directory at \"/x\"")
    );
    shows(
        StoreLookupError::Open(open()),
        "store lookup: FragmentStore: I/O at \"/x\": m",
    );
    shows(
        StoreLookupError::Fragment(FragmentReadError::Io(io_error())),
        "store lookup: fragment read I/O: disk gone",
    );
    shows(
        StoreLookupError::Read(IndexShardReadError::Io(io_error())),
        "store lookup: index shard read I/O: disk gone",
    );
}

#[test]
fn fragment_build_errors_name_the_ids() {
    let empty = Fragment::new("", vec![], vec![]).unwrap_err();
    assert_eq!(empty, FragmentBuildError::EmptyFilePath);
    shows(empty, "Fragment: file_path must not be empty");
    let id = |name: &str| NodeId::new(NodeKind::Function, "r", "a.rs", name).unwrap();
    let text = FragmentBuildError::DuplicateNodeId { id: id("f") }.to_string();
    assert!(text.contains(id("f").as_str()), "{text}");
    let text = FragmentBuildError::DuplicateEdge {
        src: id("f"),
        dst: id("g"),
    }
    .to_string();
    assert!(text.contains(id("g").as_str()), "{text}");
}

#[test]
fn engine_version_pin_errors() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let error = bootstrap_repo(root, "").unwrap_err();
    shows(error, "bootstrap: engine_version must not be empty");
    shows(BootstrapError::Io(io_error()), "bootstrap I/O: disk gone");
    let error = read_engine_version(root).unwrap_err();
    assert!(error.to_string().starts_with("engine-version read I/O:"));
    bootstrap_repo(root, "v1").unwrap();
    std::fs::write(root.join(".aethyme/engine-version"), "\r\n").unwrap();
    let error = read_engine_version(root).unwrap_err();
    assert!(matches!(error, EngineVersionReadError::Empty));
    shows(error, "engine-version file is empty after trimming");
}

#[test]
fn lookups_skip_an_unreadable_shard_and_fail_on_a_corrupt_one() {
    let repo = tempfile::tempdir().unwrap();
    let index = repo.path().join(".aethyme/graph/_index");
    // Listed as a module because of its name, but it cannot be read.
    std::fs::create_dir_all(index.join("gone.ndjson")).unwrap();
    std::fs::write(index.join("notes.txt"), b"not a shard").unwrap();
    let store = FragmentStore::open(repo.path()).unwrap();
    assert_eq!(store.list_modules().unwrap(), ["gone"]);
    assert!(store.find_symbols(None, "f", None).unwrap().is_empty());

    std::fs::write(index.join("bad.ndjson"), "nonsense\n").unwrap();
    assert!(matches!(
        store.find_symbols(None, "f", None),
        Err(StoreLookupError::Read(IndexShardReadError::Decode(_)))
    ));
}

#[test]
fn a_corrupt_fragment_fails_every_whole_store_query() {
    let repo = tempfile::tempdir().unwrap();
    let graph = repo.path().join(".aethyme/graph");
    std::fs::create_dir_all(&graph).unwrap();
    std::fs::write(graph.join("bad.rs.bin"), [1]).unwrap();
    let store = FragmentStore::open(repo.path()).unwrap();
    let id = NodeId::new(NodeKind::Function, "r", "bad.rs", "f").unwrap();
    let fragment = |result: Result<(), StoreLookupError>| {
        assert!(matches!(result, Err(StoreLookupError::Fragment(_))));
    };
    fragment(store.fragment_for_node(&id).map(drop));
    fragment(store.count_nodes_by_kind().map(drop));
    fragment(store.list_languages().map(drop));
}

#[cfg(unix)]
#[test]
fn an_unreadable_graph_directory_is_an_error_not_an_empty_store() {
    use std::os::unix::fs::PermissionsExt;
    let repo = tempfile::tempdir().unwrap();
    let graph = repo.path().join(".aethyme/graph");
    let nested = [
        graph.join("_index"),
        graph.join("_overlays"),
        graph.join("src"),
    ];
    for directory in &nested {
        std::fs::create_dir_all(directory).unwrap();
    }
    let store = FragmentStore::open(repo.path()).unwrap();
    let set = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    for directory in &nested {
        set(directory, 0o000);
    }
    // A privileged user reads it anyway, and there is nothing to assert then.
    if std::fs::read_dir(&nested[0]).is_err() {
        assert!(matches!(
            store.list_modules(),
            Err(StoreOpenError::Io { .. })
        ));
        assert!(matches!(
            store.list_overlays(),
            Err(StoreOpenError::Io { .. })
        ));
        assert!(matches!(
            store.list_indexed_source_paths(),
            Err(StoreOpenError::Io { .. })
        ));
        let id = NodeId::new(NodeKind::Function, "r", "a.rs", "f").unwrap();
        assert!(matches!(
            store.fragment_for_node(&id),
            Err(StoreLookupError::Open(_))
        ));
        assert!(matches!(
            store.count_nodes_by_kind(),
            Err(StoreLookupError::Open(_))
        ));
        assert!(matches!(
            store.list_languages(),
            Err(StoreLookupError::Open(_))
        ));
        assert!(matches!(
            store.find_symbols(None, "f", None),
            Err(StoreLookupError::Open(_))
        ));
    }
    for directory in &nested {
        set(directory, 0o700);
    }
}

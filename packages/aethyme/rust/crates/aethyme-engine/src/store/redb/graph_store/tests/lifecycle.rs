//! Publishing, resetting, installing and refusing store files.

use super::api::{SERVER, file_id, graph};
use super::*;
use redb::ReadableTableMetadata;

const COMMIT: &str = "0123456789abcdef0123";

fn metadata(commit: Option<&str>) -> RepoMetadata {
    RepoMetadata {
        root_path: "/elsewhere".into(),
        commit_hash: commit.map(str::to_string),
        indexed_at_unix: 0,
        file_count: 1,
        languages: vec![],
    }
}

fn artifact(repositories: usize, meta: Option<RepoMetadata>) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let store = GraphStore::open(temp.path()).unwrap();
    let mut session = store.begin_index().unwrap();
    for n in 0..repositories {
        let repository = RepositoryNode::new(&format!("Repo{n}"), "/elsewhere");
        insert_repository(&mut session, &repository).unwrap();
    }
    session.commit().unwrap();
    if let Some(meta) = meta {
        store.set_repo_metadata(&meta).unwrap();
    }
    drop(store);
    let path = GraphStore::final_path(temp.path());
    (temp, path)
}

#[test]
fn installing_a_cached_store_rebinds_it_without_touching_the_cache() {
    let (_cache, cached) = artifact(1, Some(metadata(Some("old"))));
    let before = std::fs::read(&cached).unwrap();
    let target = tempfile::tempdir().unwrap();
    // A staging file left by an interrupted run is replaced.
    std::fs::create_dir(target.path().join(".aethyme")).unwrap();
    std::fs::write(GraphStore::staging_path(target.path()), b"half written").unwrap();

    let meta = GraphStore::install_cached_artifact(target.path(), &cached, COMMIT).unwrap();
    let root = target.path().canonicalize().unwrap();
    assert_eq!(meta.root_path, root.to_string_lossy());
    assert_eq!(meta.commit_hash.as_deref(), Some(COMMIT));
    assert!(meta.indexed_at_unix > 0);

    let store = GraphStore::open_read_only(target.path()).unwrap();
    assert_eq!(store.repo_metadata().unwrap(), Some(meta));
    let overview = store.overview_v2(OverviewV2Limits::default()).unwrap();
    assert_eq!(
        overview.repository.unwrap().root_path,
        root.to_string_lossy()
    );
    assert!(!GraphStore::staging_path(&root).exists());
    assert_eq!(
        std::fs::read(&cached).unwrap(),
        before,
        "the cache is immutable"
    );
}

#[test]
fn unusable_cached_stores_are_refused_and_nothing_is_published() {
    let target = tempfile::tempdir().unwrap();
    let install = |source: &Path| {
        GraphStore::install_cached_artifact(target.path(), source, COMMIT)
            .unwrap_err()
            .to_string()
    };
    let (_cache, cached) = artifact(1, Some(metadata(None)));
    let link = target.path().join("link.redb");
    std::os::unix::fs::symlink(&cached, &link).unwrap();
    for source in [link.as_path(), target.path()] {
        assert_eq!(
            install(source),
            "io: invalid cached graph store: artifact is not a regular file"
        );
    }
    let (_a, no_meta) = artifact(1, None);
    assert_eq!(
        install(&no_meta),
        "io: invalid cached graph store: repository metadata is missing"
    );
    for count in [0, 2] {
        let (_b, wrong) = artifact(count, Some(metadata(None)));
        assert_eq!(
            install(&wrong),
            format!("io: invalid cached graph store: expected one repository row, found {count}")
        );
    }
    assert!(!GraphStore::final_path(target.path()).exists());

    std::fs::remove_file(GraphStore::staging_path(
        &target.path().canonicalize().unwrap(),
    ))
    .unwrap();
    std::fs::create_dir(GraphStore::staging_path(target.path())).unwrap();
    assert_eq!(
        install(&cached),
        "io: invalid cached graph store: staging destination is not a regular file"
    );
    assert!(GraphStore::staging_path(target.path()).is_dir());
}

#[test]
fn publishing_replaces_the_public_store_only_with_a_staged_one() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let public = GraphStore::open(root).unwrap();
    public.set_repo_metadata(&metadata(Some("public"))).unwrap();
    drop(public);

    let missing = GraphStore::publish_staging(root).unwrap_err();
    assert!(matches!(missing, GraphStoreError::Io(ref e) if e.kind() == ErrorKind::NotFound));

    let commit = || {
        let store = GraphStore::open_read_only(root).unwrap();
        store.repo_metadata().unwrap().and_then(|m| m.commit_hash)
    };
    assert_eq!(
        commit().as_deref(),
        Some("public"),
        "a failed publish keeps the store"
    );

    for round in ["first", "second"] {
        let staged = GraphStore::reset_staging(root).unwrap();
        assert_eq!(staged.path(), GraphStore::staging_path(root));
        assert_eq!(
            staged.repo_metadata().unwrap(),
            None,
            "staging starts empty"
        );
        staged.set_repo_metadata(&metadata(Some(round))).unwrap();
        drop(staged);
    }
    assert_eq!(commit().as_deref(), Some("public"));
    GraphStore::publish_staging(root).unwrap();
    assert_eq!(commit().as_deref(), Some("second"));
    assert!(!GraphStore::staging_path(root).exists());
}

#[test]
fn reset_discards_the_public_and_the_staged_store() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = GraphStore::open(root).unwrap();
    store.set_repo_metadata(&metadata(Some("old"))).unwrap();
    drop(store);
    drop(GraphStore::reset_staging(root).unwrap());
    let fresh = GraphStore::reset(root).unwrap();
    assert_eq!(fresh.repo_metadata().unwrap(), None);
    assert!(!GraphStore::staging_path(root).exists());
}

#[test]
fn deleting_a_file_removes_its_edges_in_every_table_and_no_others() {
    let g = graph();
    let store = GraphStore::open(g.root()).unwrap();
    let server = file_id(SERVER);
    let touching = |edges: &[Edge]| {
        edges
            .iter()
            .filter(|e| e.from == server.as_str() || e.to == server.as_str())
            .count()
    };
    let before = all_edges_from(store.db()).unwrap();
    let removed = touching(&before);
    assert!(removed > 0);
    let by_kind = |store: &GraphStore| {
        let txn = store.db().begin_read().unwrap();
        txn.open_multimap_table(EDGES_BY_KIND)
            .unwrap()
            .len()
            .unwrap()
    };
    let by_kind_before = by_kind(&store);

    store.delete_file_data(&server).unwrap();

    assert_eq!(store.get_node(&server).unwrap(), None);
    assert!(store.edges_from(&server).unwrap().is_empty());
    assert!(store.edges_to(&server).unwrap().is_empty());
    let after = all_edges_from(store.db()).unwrap();
    assert_eq!(after.len(), before.len() - removed);
    assert_eq!(touching(&after), 0);
    assert_eq!(by_kind(&store), by_kind_before - removed as u64);
    for id in [&g.route, &g.login, &g.middleware] {
        let incoming = store.edges_to(id).unwrap();
        assert!(
            incoming.iter().all(|row| row.other != server.as_str()),
            "{id}"
        );
    }
}

#[test]
fn stores_with_a_wrong_or_damaged_schema_stamp_are_refused() {
    let stamp = |root: &Path, value: Option<&[u8]>| {
        let store = GraphStore::open(root).unwrap();
        let txn = store.db().begin_write().unwrap();
        {
            let mut meta = txn.open_table(META).unwrap();
            match value {
                Some(value) => meta.insert(META_KEY_SCHEMA_VERSION, value).unwrap(),
                None => meta.remove(META_KEY_SCHEMA_VERSION).unwrap(),
            };
        }
        txn.commit().unwrap();
    };
    let found = |result: Result<(), GraphStoreError>| match result {
        Err(GraphStoreError::SchemaMismatch { found, expected }) => {
            assert_eq!(expected, SCHEMA_VERSION);
            found
        }
        Err(other) => panic!("unexpected error: {other}"),
        Ok(()) => panic!("opened a mismatched store"),
    };
    let next = (SCHEMA_VERSION + 1).to_le_bytes();
    for (value, expected) in [(&next[..], SCHEMA_VERSION + 1), (&b"13"[..], 0)] {
        let temp = tempfile::tempdir().unwrap();
        stamp(temp.path(), Some(value));
        assert_eq!(found(GraphStore::open(temp.path()).map(drop)), expected);
        assert_eq!(
            found(GraphStore::open_read_only(temp.path()).map(drop)),
            expected
        );
    }
    let temp = tempfile::tempdir().unwrap();
    stamp(temp.path(), None);
    assert_eq!(found(GraphStore::open_read_only(temp.path()).map(drop)), 0);
}

#[test]
fn a_file_that_is_not_a_database_is_an_error_not_a_store() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join(".aethyme")).unwrap();
    std::fs::write(GraphStore::final_path(temp.path()), vec![7u8; 4096]).unwrap();
    for error in [
        GraphStore::open(temp.path()).map(drop).unwrap_err(),
        GraphStore::open_read_only(temp.path())
            .map(drop)
            .unwrap_err(),
    ] {
        assert!(matches!(error, GraphStoreError::Db(_)), "{error}");
    }
    assert_eq!(
        GraphStore::detect_incompatible_file_format(temp.path()),
        None
    );
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn freshness_compares_the_indexed_commit_with_head() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    let write = |commit: Option<&str>| {
        let store = GraphStore::open(root).unwrap();
        store.set_repo_metadata(&metadata(commit)).unwrap();
    };
    let state = || {
        let store = GraphStore::open_read_only(root).unwrap();
        store.freshness(root).unwrap()
    };
    let open = |policy| ReadOnlyGraphStore::open_fresh(root, policy).map(drop);

    // No commit yet: HEAD does not resolve.
    write(Some(COMMIT));
    assert_eq!(state(), Freshness::Unknown);
    open(FreshnessPolicy::RefuseStale).unwrap();

    git(root, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    assert_eq!(
        state(),
        Freshness::Stale {
            indexed: COMMIT.into(),
            head: head.clone()
        }
    );
    open(FreshnessPolicy::Ignore).unwrap();
    let error = open(FreshnessPolicy::RefuseStale).unwrap_err().to_string();
    assert!(error.contains(&format!(
        "commit {} but HEAD is now {}",
        &COMMIT[..12],
        &head[..12]
    )));

    write(Some(&head));
    assert_eq!(state(), Freshness::Current);
    open(FreshnessPolicy::RefuseStale).unwrap();
    write(None);
    assert_eq!(state(), Freshness::Unknown);
}

#[test]
fn every_error_names_its_source() {
    let cases: Vec<(GraphStoreError, &str)> = vec![
        (std::io::Error::other("disk").into(), "io: disk"),
        (redb::Error::ValueTooLarge(1).into(), "redb: "),
        (redb::DatabaseError::DatabaseAlreadyOpen.into(), "redb: "),
        (
            redb::TransactionError::Storage(redb::StorageError::ValueTooLarge(2)).into(),
            "redb: ",
        ),
        (
            redb::TableError::TableDoesNotExist("gone".into()).into(),
            "redb: ",
        ),
        (redb::StorageError::ValueTooLarge(3).into(), "redb: "),
        (
            redb::CommitError::Storage(redb::StorageError::ValueTooLarge(4)).into(),
            "redb: ",
        ),
        (
            redb::CompactionError::Storage(redb::StorageError::ValueTooLarge(5)).into(),
            "redb: ",
        ),
        (
            redb::SetDurabilityError::PersistentSavepointModified.into(),
            "redb: ",
        ),
        (
            bincode::Error::new(bincode::ErrorKind::SizeLimit).into(),
            "bincode: ",
        ),
        (
            GraphStoreError::MissingGraphStore { path: "/x".into() },
            "graph store at /x is missing.",
        ),
        (
            GraphStoreError::IncompatibleRedbFileFormat {
                path: "/y".into(),
                found: 2,
            },
            "graph store at /y uses old redb file format v2",
        ),
        (
            GraphStoreError::SchemaMismatch {
                found: 1,
                expected: 13,
            },
            "graph store schema mismatch: found v1, expected v13",
        ),
    ];
    for (error, prefix) in cases {
        let text = error.to_string();
        assert!(text.starts_with(prefix), "{text}");
    }
}

#[test]
fn rotation_commits_the_batch_written_so_far() {
    let temp = tempfile::tempdir().unwrap();
    let store = GraphStore::open(temp.path()).unwrap();
    let large = "x".repeat(ROTATE_EVERY_BYTES);
    let source = InternedStr::from(large.clone());
    let write = |session: &mut IndexSession<'_>, which: usize| match which {
        0 => insert_area(
            session,
            &crate::model::area::AreaNode::new("Repo", &large, false),
        ),
        1 => insert_edge(
            session,
            &Edge::new("a", "b", EdgeKind::Calls, 1, source.clone()),
        ),
        _ => insert_risk(
            session,
            &RiskFlag::new("s", RiskArea::Auth, RiskLevel::Low, large.clone()),
        ),
    };
    let counts = || {
        (
            store.list_areas(None).unwrap().len(),
            edge_count_from(store.db()).unwrap(),
            store.risk_for_node_or_path("s").unwrap().len(),
        )
    };
    let mut session = store.begin_index().unwrap();
    for (which, expected) in [(0, (1, 0, 0)), (1, (1, 1, 0)), (2, (1, 1, 1))] {
        write(&mut session, which).unwrap();
        // Visible to readers before the session commits.
        assert_eq!(counts(), expected);
    }
    insert_file(&mut session, &sample_file("Repo", "small.rs", None)).unwrap();
    assert_eq!(store.resolve_file_path("small.rs").unwrap(), None);
    session.rotate().unwrap();
    assert!(store.resolve_file_path("small.rs").unwrap().is_some());
}

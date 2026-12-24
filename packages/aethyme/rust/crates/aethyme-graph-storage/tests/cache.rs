//! `GraphStoreArtifactCache`: what it serves, what it refuses, and where the
//! host cache lives.

use std::path::{Path, PathBuf};
use std::process::Command;

use aethyme_graph_storage::{
    GraphStoreArtifactCache, GraphStoreCacheEntry, GraphStoreCacheKey, main_graph,
};

fn key() -> GraphStoreCacheKey {
    GraphStoreCacheKey {
        source_tree_sha256: "a".repeat(64),
        fragment_manifest_sha256: "b".repeat(64),
        engine_version: "1.2.3".into(),
        engine_protocol_version: 4,
        storage_schema_version: 5,
    }
}

/// An entry holding one stored artifact, and the directory it lives in.
fn stored(temp: &Path) -> (GraphStoreCacheEntry, PathBuf) {
    let source = temp.join("source.redb");
    std::fs::write(&source, b"verified-store").unwrap();
    let cache = GraphStoreArtifactCache::new(temp.join("cache"));
    let entry = cache.acquire(key()).unwrap();
    let artifact = entry.store(&source).unwrap();
    assert_eq!(artifact.bytes, 14);
    let directory = artifact.path.parent().unwrap().to_path_buf();
    assert_eq!(directory, temp.join("cache").join(entry.key_sha256()));
    (entry, directory)
}

#[test]
fn lookup_misses_on_every_kind_of_unusable_entry() {
    let temp = tempfile::tempdir().unwrap();
    let (entry, directory) = stored(temp.path());
    let metadata = directory.join("metadata.json");
    let artifact = directory.join("graph_store.redb");
    let good = std::fs::read_to_string(&metadata).unwrap();

    // Metadata written for another key, under this key's directory.
    let other = good.replace("\"engine_version\": \"1.2.3\"", "\"engine_version\": \"9\"");
    std::fs::write(&metadata, other).unwrap();
    assert!(entry.lookup().unwrap().is_none());

    std::fs::write(&metadata, "{not json").unwrap();
    assert!(entry.lookup().unwrap().is_none());

    // Larger than the 64 KiB a reader is willing to load.
    std::fs::write(&metadata, vec![b' '; 64 * 1024 + 1]).unwrap();
    assert!(entry.lookup().unwrap().is_none());

    std::fs::remove_file(&metadata).unwrap();
    assert!(entry.lookup().unwrap().is_none());

    std::fs::write(&metadata, &good).unwrap();
    assert!(entry.lookup().unwrap().is_some());

    // Same length, other bytes: only the digest tells.
    std::fs::write(&artifact, b"VERIFIED-STORE").unwrap();
    assert!(entry.lookup().unwrap().is_none());

    // Truncated artifact: the length check refuses it before hashing.
    std::fs::write(&artifact, b"short").unwrap();
    assert!(entry.lookup().unwrap().is_none());
    std::fs::remove_file(&artifact).unwrap();
    assert!(entry.lookup().unwrap().is_none());
    std::fs::create_dir(&artifact).unwrap();
    assert!(entry.lookup().unwrap().is_none());
}

#[test]
fn a_held_entry_is_busy_for_a_second_nonblocking_caller() {
    let temp = tempfile::tempdir().unwrap();
    let cache = GraphStoreArtifactCache::new(temp.path().join("cache"));
    let held = cache.acquire(key()).unwrap();
    assert!(cache.try_acquire(key()).unwrap().is_none());
    drop(held);
    assert!(cache.try_acquire(key()).unwrap().is_some());
}

#[test]
fn store_refuses_sources_and_destinations_that_are_not_regular_files() {
    let temp = tempfile::tempdir().unwrap();
    let (entry, directory) = stored(temp.path());
    let error = entry.store(temp.path()).unwrap_err();
    assert_eq!(error, "graph store cache source is not a regular file");
    let error = entry.store(&temp.path().join("absent")).unwrap_err();
    assert!(
        error.starts_with("inspect graph store for caching:"),
        "{error}"
    );

    let artifact = directory.join("graph_store.redb");
    std::fs::remove_file(&artifact).unwrap();
    std::fs::create_dir(&artifact).unwrap();
    let error = entry.store(&temp.path().join("source.redb")).unwrap_err();
    assert_eq!(error, "graph cache destination is not a regular file");
}

#[cfg(unix)]
#[test]
fn entries_are_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (_entry, directory) = stored(temp.path());
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&directory), 0o700);
    for name in ["entry.lock", "graph_store.redb", "metadata.json"] {
        assert_eq!(mode(&directory.join(name)), 0o600, "{name}");
    }
}

#[test]
fn an_unusable_cache_root_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("file");
    std::fs::write(&file, b"").unwrap();
    let error = GraphStoreArtifactCache::new(file)
        .acquire(key())
        .err()
        .unwrap();
    assert!(error.starts_with("create graph cache entry:"), "{error}");
}

const PROBE: &str = "AETHYME_STORAGE_TEST_PROBE";

/// Runs in a child process with a controlled environment: prints where the two
/// host caches resolve to. Does nothing in a normal test run.
#[test]
fn environment_probe() {
    let Ok(repo) = std::env::var(PROBE) else {
        return;
    };
    let root = GraphStoreArtifactCache::for_environment(Path::new(&repo)).map(|cache| {
        let entry = cache.acquire(key()).unwrap();
        let source = Path::new(&repo).join("probe.redb");
        std::fs::write(&source, b"x").unwrap();
        entry.store(&source).unwrap().path.display().to_string()
    });
    println!("artifact={}", root.unwrap_or_else(|| "none".into()));
    let base = main_graph::host_cache_base().map(|path| path.display().to_string());
    println!("base={}", base.unwrap_or_else(|| "none".into()));
}

fn probe(repo: &Path, variables: &[(&str, &Path)]) -> (String, String) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "cache::environment_probe", "--nocapture"])
        .env(PROBE, repo)
        .env_remove("AETHYME_HOST_CACHE_DIR")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("HOME");
    for (name, value) in variables {
        command.env(name, value);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    let line = |prefix: &str| {
        text.lines()
            .find_map(|line| line.split_once(prefix).map(|(_, rest)| rest.to_string()))
            .unwrap_or_else(|| panic!("no {prefix} in {text}"))
    };
    (line("artifact="), line("base="))
}

#[test]
fn the_host_cache_follows_explicit_then_xdg_then_home() {
    // The repository must not look ephemeral when no explicit directory is set,
    // so it is the child's own temp directory that moves elsewhere.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    let explicit = root.join("explicit");
    let xdg = root.join("xdg");
    let home = root.join("home");

    let (artifact, base) = probe(
        &repo,
        &[("TMPDIR", &scratch), ("AETHYME_HOST_CACHE_DIR", &explicit)],
    );
    assert!(Path::new(&artifact).starts_with(explicit.join("graph-stores/v1")));
    assert_eq!(Path::new(&base), explicit);

    let (artifact, base) = probe(&repo, &[("TMPDIR", &scratch), ("XDG_CACHE_HOME", &xdg)]);
    assert!(Path::new(&artifact).starts_with(xdg.join("aethyme/graph-stores/v1")));
    assert_eq!(Path::new(&base), xdg.join("aethyme"));

    let under_home = if cfg!(target_os = "macos") {
        "Library/Caches/Aethyme"
    } else {
        ".cache/aethyme"
    };
    let (artifact, base) = probe(&repo, &[("TMPDIR", &scratch), ("HOME", &home)]);
    assert!(Path::new(&artifact).starts_with(home.join(under_home).join("graph-stores/v1")));
    assert_eq!(Path::new(&base), home.join(under_home));

    assert_eq!(
        probe(&repo, &[("TMPDIR", &scratch)]),
        ("none".into(), "none".into())
    );
    // A repository inside the temp directory gets no shared cache.
    let (artifact, _) = probe(&repo, &[("TMPDIR", &root), ("HOME", &home)]);
    assert_eq!(artifact, "none");
}

#[test]
fn a_main_graph_root_without_an_override_lives_under_the_host_cache() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let explicit = root.join("explicit");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "cache::main_graph_probe", "--nocapture"])
        .env(PROBE, &root)
        .env("AETHYME_HOST_CACHE_DIR", &explicit)
        .env_remove("AETHYME_MAIN_GRAPH_DIR");
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let expected = format!("root={}", explicit.join("main-graphs/ab-1").display());
    assert!(text.lines().any(|line| line.ends_with(&expected)), "{text}");
}

#[test]
fn main_graph_probe() {
    if std::env::var_os(PROBE).is_some() {
        let root = main_graph::main_graph_root("ab-1").unwrap();
        println!("root={}", root.display());
    }
}

#[cfg(unix)]
#[test]
fn metadata_that_cannot_be_inspected_is_an_error_not_a_miss() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (entry, directory) = stored(temp.path());
    let set = |mode| {
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    set(0o000);
    let privileged = std::fs::read_dir(&directory).is_ok();
    let result = entry.lookup();
    set(0o700);
    if !privileged {
        assert!(
            result
                .unwrap_err()
                .starts_with("inspect graph cache metadata")
        );
    }
}

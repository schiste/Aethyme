//! The committed-fragment authority manifest and the repository policy.

use std::path::Path;
use std::process::Command;

use aethyme_graph_storage::{
    GRAPH_MANIFEST_RELPATH, GraphAuthority, GraphAuthorityManifest, GraphIntegrityPolicy,
    GraphIntegrityPolicyError, GraphManifestError, committed_source_tree_digest,
    graph_fragment_set_digest, write_graph_authority_manifest,
};

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success());
}

/// A plain clone with one commit and one fragment file.
fn repository() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("source.rs"), "fn one() {}\n").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "source"]);
    std::fs::create_dir_all(repo.path().join(".aethyme/graph/src")).unwrap();
    std::fs::write(repo.path().join(".aethyme/graph/src/a.bin"), b"one").unwrap();
    repo
}

fn write(root: &Path) -> Result<GraphAuthorityManifest, GraphManifestError> {
    write_graph_authority_manifest(root, "HEAD", "owner/repo", "v1")
}

#[test]
fn the_manifest_binds_the_tree_and_the_fragment_bytes() {
    let repo = repository();
    let root = repo.path();
    let manifest = write(root).unwrap();
    assert_eq!(manifest.repository, "owner/repo");
    assert_eq!(
        manifest.source_tree_sha256,
        committed_source_tree_digest(root, "HEAD").unwrap()
    );
    assert_eq!(
        manifest.fragment_set_sha256,
        graph_fragment_set_digest([(".aethyme/graph/src/a.bin", "100644", &b"one"[..])])
    );
    let bytes = std::fs::read(root.join(GRAPH_MANIFEST_RELPATH)).unwrap();
    assert_eq!(GraphAuthorityManifest::decode(&bytes).unwrap(), manifest);
    // Writing again reads past the manifest itself: nothing moves.
    assert_eq!(write(root).unwrap(), manifest);

    std::fs::write(root.join(".aethyme/graph/src/a.bin"), b"two").unwrap();
    assert_ne!(
        write(root).unwrap().fragment_set_sha256,
        manifest.fragment_set_sha256
    );
}

#[cfg(unix)]
#[test]
fn an_executable_bit_changes_the_fragment_set_and_a_link_is_refused() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let repo = repository();
    let root = repo.path();
    let plain = write(root).unwrap();
    let fragment = root.join(".aethyme/graph/src/a.bin");
    std::fs::set_permissions(&fragment, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        write(root).unwrap().fragment_set_sha256,
        graph_fragment_set_digest([(".aethyme/graph/src/a.bin", "100755", &b"one"[..])])
    );
    assert_ne!(
        plain.fragment_set_sha256,
        write(root).unwrap().fragment_set_sha256
    );
    symlink(&fragment, root.join(".aethyme/graph/src/link.bin")).unwrap();
    let error = GraphAuthorityManifest::build(root, "HEAD", "r", "v1").unwrap_err();
    assert!(
        matches!(error, GraphManifestError::NonRegularPath(_)),
        "{error}"
    );
}

#[test]
fn manifest_failures_are_typed() {
    let plain = tempfile::tempdir().unwrap();
    let error = committed_source_tree_digest(plain.path(), "HEAD").unwrap_err();
    assert!(matches!(error, GraphManifestError::Git(_)), "{error}");
    let error = committed_source_tree_digest(&plain.path().join("no"), "HEAD").unwrap_err();
    assert!(matches!(error, GraphManifestError::Io { .. }), "{error}");

    let repo = repository();
    let root = repo.path();
    std::fs::remove_dir_all(root.join(".aethyme/graph")).unwrap();
    let error = GraphAuthorityManifest::build(root, "HEAD", "r", "v1").unwrap_err();
    assert!(matches!(error, GraphManifestError::Io { .. }), "{error}");
    std::fs::create_dir_all(root.join(GRAPH_MANIFEST_RELPATH)).unwrap();
    let error = write(root).unwrap_err();
    assert!(matches!(error, GraphManifestError::Io { .. }), "{error}");
    let error = write_graph_authority_manifest(&root.join("no"), "HEAD", "r", "v1").unwrap_err();
    assert!(matches!(error, GraphManifestError::Io { .. }), "{error}");

    assert!(matches!(
        GraphAuthorityManifest::decode(b"{"),
        Err(GraphManifestError::Decode(_))
    ));
    let newer = br#"{"schema_version":2,"repository":"r","engine_version":"v",
        "source_tree_sha256":"a","fragment_set_sha256":"b"}"#;
    assert!(matches!(
        GraphAuthorityManifest::decode(newer),
        Err(GraphManifestError::UnsupportedSchema(2))
    ));
}

#[test]
fn a_policy_that_is_not_exactly_understood_is_refused() {
    let default = GraphIntegrityPolicy::default();
    for text in ["", "[graph]\n", "[other]\nx=1\n"] {
        assert_eq!(
            GraphIntegrityPolicy::parse(text).unwrap(),
            default,
            "{text}"
        );
    }
    let off = GraphIntegrityPolicy::parse("[graph]\nauthority='disabled'\n").unwrap();
    assert_eq!(off.authority, GraphAuthority::Disabled);
    assert!(!off.enforces_committed_fragments());

    for (text, message) in [
        ("graph = 1", "[graph] must be a TOML table"),
        ("[graph]\nauthority=1", "graph.authority must be a string"),
        (
            "[graph]\nauthority='x'",
            "unsupported graph.authority \"x\"",
        ),
        (
            "[graph]\nauthority='disabled'\nrepository=1",
            "graph.repository must be a string",
        ),
        (
            "[graph]\nauthority='disabled'\nrepository=''",
            "graph.repository must be non-empty and contain no ':'",
        ),
        (
            "[graph]\nauthority='disabled'\nrepository='a:b'",
            "graph.repository must be non-empty and contain no ':'",
        ),
        (
            "[graph]\nauthority='committed_fragments'",
            "graph.repository is required for committed_fragments authority",
        ),
    ] {
        let error = GraphIntegrityPolicy::parse(text).unwrap_err();
        assert!(
            matches!(error, GraphIntegrityPolicyError::Invalid { .. }),
            "{error}"
        );
        assert!(error.to_string().contains(message), "{error}");
    }
    assert!(matches!(
        GraphIntegrityPolicy::parse("["),
        Err(GraphIntegrityPolicyError::Parse { .. })
    ));
}

#[test]
fn the_policy_digest_separates_authority_and_repository() {
    let digest = |text: &str| GraphIntegrityPolicy::parse(text).unwrap().digest();
    let disabled = digest("");
    let a = digest("[graph]\nauthority='committed_fragments'\nrepository='a'\n");
    let b = digest("[graph]\nauthority='committed_fragments'\nrepository='b'\n");
    assert_eq!(disabled.len(), 64);
    assert!(disabled != a && a != b);
}

#[test]
fn loading_reads_the_config_file_and_reports_an_unreadable_one() {
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join(".aethyme");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[graph]\nauthority='committed_fragments'\nrepository='o/r'\n",
    )
    .unwrap();
    let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
    assert!(policy.enforces_committed_fragments());
    std::fs::write(dir.join("config.toml"), [0xff, 0xfe]).unwrap();
    let error = GraphIntegrityPolicy::load(repo.path()).unwrap_err();
    assert!(
        matches!(error, GraphIntegrityPolicyError::Read { .. }),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_graph_entry_fails_the_manifest_instead_of_being_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let repo = repository();
    let graph = repo.path().join(".aethyme/graph");
    let hidden = graph.join("hidden");
    std::fs::create_dir_all(&hidden).unwrap();
    let secret = hidden.join("a.bin");
    std::fs::write(&secret, "x").unwrap();
    let set = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let build = || GraphAuthorityManifest::build(repo.path(), "HEAD", "r", "v1");
    // Unreadable file, then a directory that lists names it cannot stat.
    set(&secret, 0o000);
    let privileged = std::fs::read(&secret).is_ok();
    let unreadable = build();
    set(&secret, 0o600);
    set(&hidden, 0o400);
    let unsearchable = build();
    set(&hidden, 0o700);
    if !privileged {
        for result in [unreadable, unsearchable] {
            let GraphManifestError::Io { path, .. } = result.unwrap_err() else {
                panic!("expected an I/O error");
            };
            assert!(path.ends_with("hidden/a.bin"), "{path:?}");
        }
    }
}

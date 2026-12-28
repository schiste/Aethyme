//! Ignored directories that count as rebuildable output.

use super::*;

#[test]
fn whole_checkout_names_cover_the_unattended_artifact_catalog() {
    for kind in crate::artifact_catalog::CATALOG {
        if kind.unattended {
            assert!(BUILT_IN_REGENERABLE.contains(&kind.name), "{}", kind.name);
        }
    }
}

#[test]
fn ignored_directories_require_output_evidence_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    assert!(!policy.strict);
    for path in [
        "node_modules/pkg/server.pem",
        ".pnpm-store/.env",
        "unknown-data/local.sqlite",
        ".chau7/sessions/transcript.json",
        ".aethyme/state.json",
        "assets/build/logo.svg",
        "target-notes/plan.md",
    ] {
        touch(root, path);
    }
    for path in ["node_modules/", ".pnpm-store/"] {
        assert_eq!(classify(root, path, &policy), Ok(()), "{path}");
    }
    for path in [
        "unknown-data/",
        ".chau7/",
        ".aethyme/",
        "assets/build/",
        "target-notes/",
    ] {
        assert!(classify(root, path, &policy).is_err(), "{path}");
    }
    // No recursive scan: an unresolvable package-fixture link is ignored.
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        root.join("does-not-exist"),
        root.join("node_modules/dangling"),
    )
    .unwrap();
    assert_eq!(classify(root, "node_modules/", &policy), Ok(()));
}

#[test]
fn a_cache_directory_tag_declares_an_ignored_directory_regenerable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    touch(root, "tool-cache/objects/ab/cdef");
    std::fs::write(root.join("tool-cache/CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
    assert_eq!(classify(root, "tool-cache/", &policy), Ok(()));

    // A wrong signature, a tag in a subdirectory only, or a tag that is
    // a symlink proves nothing.
    touch(root, "near-miss/data.bin");
    std::fs::write(
        root.join("near-miss/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc56\n",
    )
    .unwrap();
    assert!(classify(root, "near-miss/", &policy).is_err());
    touch(root, "mixed/reports/summary.json");
    std::fs::create_dir_all(root.join("mixed/tagged")).unwrap();
    std::fs::write(root.join("mixed/tagged/CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
    assert!(classify(root, "mixed/", &policy).is_err());
    #[cfg(unix)]
    {
        touch(root, "linked-tag/data.bin");
        std::os::unix::fs::symlink(
            root.join("tool-cache/CACHEDIR.TAG"),
            root.join("linked-tag/CACHEDIR.TAG"),
        )
        .unwrap();
        assert!(classify(root, "linked-tag/", &policy).is_err());
    }

    // Secrets, keys, databases and broker state beneath the tag keep it.
    for protected in [
        "nested/.env",
        "nested/.env.local",
        "deploy.pem",
        "state/app.sqlite",
        "x/.aethyme/state.json",
    ] {
        let name = format!("guarded-{}", protected.len());
        touch(root, &format!("{name}/{protected}"));
        std::fs::write(root.join(&name).join("CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
        assert!(
            classify(root, &format!("{name}/"), &policy).is_err(),
            "{protected}"
        );
    }
}

#[test]
fn witnessed_test_tool_outputs_are_regenerable_and_lookalikes_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    touch(root, ".hypothesis/examples/0a1b/2c3d");
    touch(root, ".hypothesis/.gitignore");
    assert_eq!(classify(root, ".hypothesis/", &policy), Ok(()));
    touch(root, "playwright-report/index.html");
    touch(root, "playwright-report/data/0123.png");
    assert_eq!(classify(root, "playwright-report/", &policy), Ok(()));
    std::fs::create_dir_all(root.join("test-results/spec-chromium")).unwrap();
    std::fs::write(
        root.join("test-results/.last-run.json"),
        r#"{"status":"passed","failedTests":[]}"#,
    )
    .unwrap();
    assert_eq!(classify(root, "test-results/", &policy), Ok(()));

    let other = tempfile::tempdir().unwrap();
    let root = other.path();
    // A person's notes beside the tool's entries, a report folder with
    // extra files, or a results folder no Playwright run wrote.
    touch(root, ".hypothesis/examples/0a1b/2c3d");
    touch(root, ".hypothesis/notes.md");
    assert!(classify(root, ".hypothesis/", &policy).is_err());
    touch(root, "playwright-report/index.html");
    touch(root, "playwright-report/summary.xlsx");
    assert!(classify(root, "playwright-report/", &policy).is_err());
    touch(root, "test-results/junit.xml");
    assert!(classify(root, "test-results/", &policy).is_err());
    std::fs::write(root.join("test-results/.last-run.json"), "not json").unwrap();
    assert!(classify(root, "test-results/", &policy).is_err());
}

/// A protected file nested two levels deep keeps each witnessed test-tool
/// directory, however well its top level matches the tool's layout.
#[test]
fn witnessed_test_tool_outputs_keep_a_nested_protected_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    touch(root, ".hypothesis/examples/0a1b/.env");
    assert!(classify(root, ".hypothesis/", &policy).is_err());
    touch(root, "playwright-report/index.html");
    touch(root, "playwright-report/data/attachments/deploy.pem");
    assert!(classify(root, "playwright-report/", &policy).is_err());
    std::fs::create_dir_all(root.join("test-results")).unwrap();
    std::fs::write(
        root.join("test-results/.last-run.json"),
        r#"{"status":"passed"}"#,
    )
    .unwrap();
    touch(root, "test-results/spec-chromium/state/app.sqlite");
    assert!(classify(root, "test-results/", &policy).is_err());
}

/// Every protected name keeps a tagged cache when it sits two levels
/// below the tag; a public key alone does not.
#[test]
fn every_protected_name_keeps_a_tagged_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    for (index, name) in [
        "server.key",
        "bundle.p12",
        "bundle.pfx",
        "app.db",
        "app.sqlite3",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        ".netrc",
        ".npmrc",
        ".pypirc",
        "credentials.json",
        "vault.kdbx",
        ".envrc",
        "app.db-wal",
        "cache.sqlite-shm",
        "infra.tfstate",
        "infra.tfstate.backup",
        ".git-credentials",
        ".pgpass",
        "release.jks",
        "debug.keystore",
    ]
    .into_iter()
    .enumerate()
    {
        let cache = format!("guarded-cache-{index}");
        touch(root, &format!("{cache}/nested/deeper/{name}"));
        std::fs::write(root.join(&cache).join("CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
        assert!(
            classify(root, &format!("{cache}/"), &policy).is_err(),
            "{name}"
        );
    }
    touch(root, "public-cache/nested/deeper/id_ed25519.pub");
    std::fs::write(root.join("public-cache/CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
    assert_eq!(classify(root, "public-cache/", &policy), Ok(()));
}

/// `.hypothesis` needs one of its stores, not only its ignore file, and
/// an oversized `.last-run.json` proves nothing.
#[test]
fn test_tool_witnesses_require_their_store_and_a_bounded_status_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    touch(root, ".hypothesis/.gitignore");
    assert!(classify(root, ".hypothesis/", &policy).is_err());
    std::fs::create_dir_all(root.join("test-results")).unwrap();
    let padding = " ".repeat(1024 * 1024);
    std::fs::write(
        root.join("test-results/.last-run.json"),
        format!(r#"{{"status":"passed"}}{padding}"#),
    )
    .unwrap();
    assert!(classify(root, "test-results/", &policy).is_err());
}

#[test]
fn standalone_ignored_files_and_invalid_paths_remain_protected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    for path in [".env", "private.sqlite", "notes.txt", "node_modules"] {
        touch(root, path);
        assert!(classify(root, path, &policy).is_err(), "{path}");
    }
    touch(root, ".DS_Store");
    assert_eq!(classify(root, ".DS_Store", &policy), Ok(()));
    touch(root, ".aethyme/generated/experience-status.md");
    assert_eq!(
        classify(root, ".aethyme/generated/experience-status.md", &policy),
        Ok(())
    );
    touch(root, ".aethyme/local-state.json");
    assert!(classify(root, ".aethyme/local-state.json", &policy).is_err());
    for path in ["../unknown-data/", "/unknown-data/", "node_modules/../.env"] {
        assert!(classify(root, path, &policy).is_err(), "{path}");
    }
}

#[test]
fn strict_cleanup_requires_no_ignored_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy {
        strict: true,
        ..Default::default()
    };
    touch(root, "node_modules/pkg/index.js");
    touch(root, "unknown-data/local.sqlite");
    touch(root, ".DS_Store");
    touch(root, ".aethyme/generated/experience-status.md");
    for path in [
        "node_modules/",
        "unknown-data/",
        ".DS_Store",
        ".aethyme/generated/experience-status.md",
    ] {
        let reason = classify(root, path, &policy).unwrap_err();
        assert!(reason.contains("strict cleanup"), "{path}: {reason}");
    }
}

#[cfg(unix)]
#[test]
fn dependency_root_links_are_classified_without_following_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::os::unix::fs::symlink(root.join("missing"), root.join("node_modules")).unwrap();
    assert_eq!(classify(root, "node_modules", &Default::default()), Ok(()));
    // A link with an unknown name is not assumed to point at a directory.
    std::os::unix::fs::symlink(root.join("missing"), root.join("unknown-link")).unwrap();
    assert!(classify(root, "unknown-link", &Default::default()).is_err());
}

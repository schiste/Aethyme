//! Standalone ignored files: patterns, protected names and generated files.

use super::*;

fn regenerable_policy(globs: &[&str]) -> AutoCleanupPolicy {
    AutoCleanupPolicy {
        regenerable: globs.iter().map(|glob| (*glob).to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn a_file_pattern_releases_only_the_standalone_files_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = regenerable_policy(&["reports/quality-*.json", "apps/*/public/_routes.json"]);
    for released in ["reports/quality-1.json", "apps/web/public/_routes.json"] {
        touch(root, released);
        assert_eq!(classify(root, released, &policy), Ok(()), "{released}");
        assert!(
            classify(root, released, &AutoCleanupPolicy::default()).is_err(),
            "{released} is kept without the pattern"
        );
    }
    // `*` stays within one component, so neither a deeper file nor a
    // sibling the pattern does not name is released.
    for kept in [
        "reports/quality-1.txt",
        "reports/summary.json",
        "reports/nested/quality-2.json",
        "apps/web/nested/public/_routes.json",
    ] {
        touch(root, kept);
        let reason = classify(root, kept, &policy).unwrap_err();
        assert!(
            reason.contains("is not inside a recognised build-output directory"),
            "{kept}: {reason}"
        );
    }
}

#[test]
fn a_directory_pattern_does_not_release_a_standalone_file_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = regenerable_policy(&["*-cache", "**/generated"]);
    // Directory roots keep their existing match, where `*` crosses `/`.
    touch(root, "src/tool-cache/index.bin");
    assert_eq!(classify(root, "src/tool-cache/", &policy), Ok(()));
    touch(root, "lib/generated/out.json");
    assert_eq!(classify(root, "lib/generated/", &policy), Ok(()));
    // Files those patterns would reach under the directory match stay.
    for kept in ["src/app-cache", "docs/generated"] {
        touch(root, kept);
        let reason = classify(root, kept, &policy).unwrap_err();
        assert!(
            reason.contains("is not inside a recognised build-output directory"),
            "{kept}: {reason}"
        );
    }
}

#[test]
fn a_configured_pattern_never_releases_a_protected_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = regenerable_policy(&["reports/*"]);
    touch(root, "reports/report.json");
    assert_eq!(classify(root, "reports/report.json", &policy), Ok(()));
    for protected in [
        "reports/signing.pem",
        "reports/.env.ci",
        "reports/.envrc",
        "reports/.env-prod",
        "reports/.ENV",
        "reports/Signing.PEM",
        "reports/id_ed25519",
        "reports/cache.sqlite3",
        "reports/cache.sqlite-wal",
        "reports/app.db-wal",
        "reports/app.db-shm",
        "reports/app.db-journal",
        "reports/credentials.json",
        "reports/.npmrc",
        "reports/.git-credentials",
        "reports/.pgpass",
        "reports/infra.tfstate",
        "reports/infra.tfstate.backup",
        "reports/release.jks",
        "reports/debug.keystore",
    ] {
        touch(root, protected);
        let reason = classify(root, protected, &policy).unwrap_err();
        assert!(reason.contains("protected name"), "{protected}: {reason}");
    }

    // A protected directory component keeps a file the pattern names,
    // not only a protected basename. (A glob naming the directory itself
    // would release it through the directory rule, which is unchanged.)
    let nested = regenerable_policy(&["runs/*/out.json"]);
    touch(root, "runs/run-1/out.json");
    assert_eq!(classify(root, "runs/run-1/out.json", &nested), Ok(()));
    for protected in [
        "runs/.env.d/out.json",
        "runs/state.tfstate.d/out.json",
        "runs/VAULT.KDBX/out.json",
    ] {
        touch(root, protected);
        let reason = classify(root, protected, &nested).unwrap_err();
        assert!(reason.contains("protected name"), "{protected}: {reason}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_pattern_releases_only_regular_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("reports")).unwrap();
    let policy = regenerable_policy(&["reports/q-*"]);
    assert!(
        Command::new("mkfifo")
            .arg(root.join("reports/q-pipe"))
            .status()
            .unwrap()
            .success()
    );
    let _listener = std::os::unix::net::UnixListener::bind(root.join("reports/q-sock")).unwrap();
    for special in ["reports/q-pipe", "reports/q-sock"] {
        let reason = classify(root, special, &policy).unwrap_err();
        assert!(
            reason.contains("is not inside a recognised build-output directory"),
            "{special}: {reason}"
        );
    }
    touch(root, "reports/q-file");
    assert_eq!(classify(root, "reports/q-file", &policy), Ok(()));
}

#[test]
fn strict_mode_keeps_a_file_a_pattern_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy {
        strict: true,
        ..regenerable_policy(&["reports/quality-*.json"])
    };
    touch(root, "reports/quality-1.json");
    let reason = classify(root, "reports/quality-1.json", &policy).unwrap_err();
    assert!(reason.contains("strict cleanup"), "{reason}");
}

#[cfg(unix)]
#[test]
fn a_file_pattern_judges_a_link_by_itself_and_never_follows_it() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(root.join("reports")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("id_ed25519"), "private\n").unwrap();
    let policy = regenerable_policy(&["reports/quality-*.json", "reports/*.pem"]);

    // Judged by the link's own name; removing it only unlinks it.
    symlink(
        outside.join("id_ed25519"),
        root.join("reports/quality-link.json"),
    )
    .unwrap();
    assert_eq!(
        classify(&root, "reports/quality-link.json", &policy),
        Ok(())
    );
    // Following a dangling link would fail to stat it.
    symlink(
        outside.join("missing"),
        root.join("reports/quality-dangling.json"),
    )
    .unwrap();
    assert_eq!(
        classify(&root, "reports/quality-dangling.json", &policy),
        Ok(())
    );
    // A link whose own name is protected stays even when configured.
    symlink(outside.join("id_ed25519"), root.join("reports/signing.pem")).unwrap();
    let reason = classify(&root, "reports/signing.pem", &policy).unwrap_err();
    assert!(reason.contains("protected name"), "{reason}");
    assert!(outside.join("id_ed25519").is_file());
}

#[test]
fn a_standalone_file_blocker_names_the_line_that_releases_exactly_it() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let entry = |blockers: &[&str]| KeepMemoEntry {
        head: "head".into(),
        policy: String::new(),
        fingerprint: Vec::new(),
        blockers: blockers
            .iter()
            .map(|blocker| (*blocker).to_string())
            .collect(),
        sessions: vec![1],
        reason: String::new(),
        recorded_at_ms: 0,
        code: String::new(),
        upstream: None,
    };
    let mut memo = decode_keep_memo(None);
    memo.entries.insert(
        first.to_string_lossy().into_owned(),
        entry(&[
            "reports/quality-1.json",
            "reports/[draft] v1.json",
            "keys/server.pem",
            "notes.txt",
            "project-cache/",
        ]),
    );
    memo.entries.insert(
        second.to_string_lossy().into_owned(),
        entry(&["reports/quality-1.json"]),
    );
    let rows = blocked_by_ignored_from_memo(&memo);
    let row = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name}: {rows:#?}"))
    };

    let quality = row("reports/quality-1.json");
    assert_eq!(quality.checkouts, 2, "one row per path across checkouts");
    assert_eq!(
        quality.config_line.as_deref(),
        Some("[cleanup] regenerable = [\"reports/quality-1.json\"]")
    );
    assert_eq!(quality.config_refusal, None);
    // Each line is valid configuration that releases exactly its file.
    std::fs::create_dir_all(dir.path().join(".aethyme")).unwrap();
    touch(&first, "reports/other.json");
    for name in ["reports/quality-1.json", "reports/[draft] v1.json"] {
        let line = row(name).config_line.expect(name);
        let body = line.strip_prefix("[cleanup] ").expect(&line);
        std::fs::write(
            dir.path().join(".aethyme/config.toml"),
            format!("[cleanup]\n{body}\n"),
        )
        .unwrap();
        let policy = AutoCleanupPolicy::load(dir.path()).unwrap();
        touch(&first, name);
        assert_eq!(classify(&first, name, &policy), Ok(()), "{line}");
        assert!(
            classify(&first, "reports/other.json", &policy).is_err(),
            "{line} names only {name}"
        );
    }

    let key = row("keys/server.pem");
    assert_eq!(key.config_line, None);
    assert!(
        key.config_refusal
            .as_deref()
            .is_some_and(|refusal| refusal.contains("protected name")),
        "{key:?}"
    );
    // A root file a pattern cannot name without also naming ordinary
    // root files gets no line either.
    let notes = row("notes.txt");
    assert_eq!(notes.config_line, None);
    assert!(
        notes
            .config_refusal
            .as_deref()
            .is_some_and(|refusal| refusal.contains("secret or ordinary root-file")),
        "{notes:?}"
    );
    // A name the escaper cannot express says so, not that it is a secret.
    for unnameable in ["reports/trailing\\", "reports/two\nlines.json"] {
        let refusal = regenerable_file_config_line(unnameable).unwrap_err();
        assert!(
            refusal.contains("cannot be named by a [cleanup] regenerable pattern"),
            "{unnameable:?}: {refusal}"
        );
    }
    let directory = row("project-cache/");
    assert_eq!(
        directory.config_line.as_deref(),
        Some("[cleanup] regenerable = [\"project-cache\"]")
    );
    assert_eq!(directory.config_refusal, None);
}

/// Write Aethyme's generated bytes for `relative` under `root`.
fn write_generated(root: &Path, relative: &str) -> String {
    let content = aethyme_enhance::deploy::generated_artifact_contents(relative)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{relative} is not a generated artifact"));
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, &content).unwrap();
    content
}

#[test]
fn unmodified_generated_artifacts_are_disposable_and_edits_stay_protected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let policy = AutoCleanupPolicy::default();
    let settings = write_generated(root, ".claude/settings.local.json");
    write_generated(root, ".claude/hooks/aethyme-load-context.sh");
    assert_eq!(
        classify(root, ".claude/settings.local.json", &policy),
        Ok(())
    );
    assert_eq!(classify(root, ".claude/hooks/", &policy), Ok(()));
    assert_eq!(
        classify(root, ".claude/hooks/aethyme-load-context.sh", &policy),
        Ok(())
    );
    touch(root, ".claude/hooks/.DS_Store");
    assert_eq!(classify(root, ".claude/hooks/", &policy), Ok(()));

    // One changed byte (a harness adding permissions, a person editing)
    // keeps the existing protection and its message.
    let mut edited = settings.into_bytes();
    let last = edited.len() - 2;
    edited[last] = b' ';
    std::fs::write(root.join(".claude/settings.local.json"), &edited).unwrap();
    assert_eq!(
        classify(root, ".claude/settings.local.json", &policy),
        Err("ignored path .claude/settings.local.json is not inside a recognised build-output directory".into())
    );
    // An unknown file beside the generated hook protects the directory.
    touch(root, ".claude/hooks/mine.sh");
    assert_eq!(
        classify(root, ".claude/hooks/", &policy),
        Err("ignored path .claude/hooks/ is not a recognised build-output directory".into())
    );
    // A generated file's name elsewhere, or a backup deploy made of the
    // user's settings, is not generated.
    touch(root, "docs/settings.local.json");
    assert!(classify(root, "docs/settings.local.json", &policy).is_err());
    touch(root, ".claude/settings.local.json.bak");
    assert!(classify(root, ".claude/settings.local.json.bak", &policy).is_err());

    // Strict mode still keeps every ignored leftover.
    let strict = AutoCleanupPolicy {
        strict: true,
        ..Default::default()
    };
    write_generated(root, ".codex/skills/aethyme/SKILL.md");
    let reason = classify(root, ".codex/skills/aethyme/SKILL.md", &strict).unwrap_err();
    assert!(reason.contains("strict cleanup"), "{reason}");
    assert_eq!(
        classify(root, ".codex/skills/aethyme/SKILL.md", &policy),
        Ok(())
    );
}

#[cfg(unix)]
#[test]
fn generated_artifact_links_are_not_followed_or_proven() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let outside = tempfile::tempdir().unwrap();
    write_generated(outside.path(), ".claude/settings.local.json");
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join(".claude/settings.local.json"),
        root.join(".claude/settings.local.json"),
    )
    .unwrap();
    assert!(classify(root, ".claude/settings.local.json", &Default::default()).is_err());
    std::os::unix::fs::symlink(outside.path().join(".claude"), root.join(".claude/hooks")).unwrap();
    assert!(classify(root, ".claude/hooks", &Default::default()).is_err());
}

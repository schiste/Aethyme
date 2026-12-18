//! Which toolchains may go: only exact versions nothing names, runs or
//! extends, and none when that could not be established.

use super::rules::Discovery;
use super::rules::RuleId;
use super::rules::tests::age;
use super::scratch::Cwds;
use super::toolchains::{Evidence, discover, names, needed, pins};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const RUST: &str = ".rustup/toolchains";
const NODE: &str = ".volta/tools/image/node";

fn install(home: &Path, root: &str, name: &str) -> PathBuf {
    let path = home.join(root).join(name);
    std::fs::create_dir_all(path.join("lib/node_modules/npm")).unwrap();
    std::fs::write(path.join("lib/tool"), b"0123456789").unwrap();
    for dir in [path.join("lib/tool"), path.join("lib"), path.clone()] {
        age(&dir, 40);
    }
    path
}

/// The candidates' directory names and every skip's `name: reason`.
fn judge(home: &Path, pins: Result<String, String>, open: Cwds) -> (Vec<String>, Vec<String>) {
    let mut out = Discovery::default();
    let mut evidence = Some(Evidence { pins, open });
    let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
    discover(
        home,
        super::rules::days_ago(crate::storage_ledger::now_ms(), 14),
        Instant::now() + Duration::from_secs(60),
        &mut || evidence.take().expect("evidence is read once"),
        &mut out,
    );
    let mut going: Vec<_> = out.candidates.iter().map(|c| name(&c.path)).collect();
    going.sort();
    let kept = out
        .skipped
        .iter()
        .map(|skip| format!("{}: {}", name(&skip.path), skip.reason))
        .collect();
    (going, kept)
}

#[test]
fn only_old_exact_versions_nothing_needs_are_proposed() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    install(&home, RUST, "1.92.0-aarch64-apple-darwin");
    install(&home, RUST, "1.96.0-aarch64-apple-darwin");
    install(&home, RUST, "nightly-2026-01-31-aarch64-apple-darwin");
    install(&home, RUST, "stable-aarch64-apple-darwin");
    install(&home, RUST, "nightly-aarch64-apple-darwin");
    let built = home.join("my-rust");
    std::fs::create_dir_all(&built).unwrap();
    std::os::unix::fs::symlink(&built, home.join(RUST).join("1.90.0-linked")).unwrap();
    install(&home, NODE, "20.1.0");
    let running = install(&home, NODE, "22.1.0");
    let global = install(&home, NODE, "24.15.0");
    std::fs::create_dir_all(global.join("lib/node_modules/@openai/codex")).unwrap();
    age(&global.join("lib"), 40);
    let targets = install(&home, RUST, "1.93.0-aarch64-apple-darwin");
    std::fs::create_dir_all(targets.join("lib/rustlib/wasm32")).unwrap();
    age(&targets.join("lib"), 40);
    let linked = install(&home, NODE, "25.1.0");
    std::os::unix::fs::symlink(&built, linked.join("lib/node_modules/mine")).unwrap();
    let fresh = install(&home, NODE, "26.1.0");
    std::fs::write(fresh.join("new"), b"x").unwrap();

    let (going, kept) = judge(
        &home,
        Ok("channel = \"1.96.0\"".into()),
        Cwds::Known(vec![running.join("bin/node")]),
    );
    assert_eq!(
        going,
        [
            "1.92.0-aarch64-apple-darwin",
            "20.1.0",
            "nightly-2026-01-31-aarch64-apple-darwin"
        ]
    );
    for expected in [
        "1.96.0-aarch64-apple-darwin: named_by_a_pin",
        "stable-aarch64-apple-darwin: not_an_exact_version",
        "nightly-aarch64-apple-darwin: not_an_exact_version",
        "22.1.0: in_use",
        "24.15.0: holds_global_packages",
        "25.1.0: holds_global_packages",
        "1.93.0-aarch64-apple-darwin: installed_or_changed_recently",
        "26.1.0: installed_or_changed_recently",
    ] {
        assert!(
            kept.iter().any(|skip| skip == expected),
            "{expected}: {kept:#?}"
        );
    }
}

#[test]
fn unknown_evidence_keeps_every_toolchain() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    install(&home, RUST, "1.92.0-aarch64-apple-darwin");
    let none = || Cwds::Known(Vec::new());
    assert_eq!(judge(&home, Ok(String::new()), none()).0.len(), 1);
    assert!(judge(&home, Err("unreadable".into()), none()).0.is_empty());
    assert!(
        judge(&home, Ok(String::new()), Cwds::Unknown("lsof".into()))
            .0
            .is_empty()
    );
}

#[test]
fn a_build_started_after_discovery_keeps_its_toolchain() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let path = install(&home, RUST, "1.92.0-aarch64-apple-darwin");
    let cutoff = super::rules::days_ago(crate::storage_ledger::now_ms(), 14);
    let ask = |open: Vec<PathBuf>| {
        let evidence = Evidence {
            pins: Ok(String::new()),
            open: Cwds::Known(open),
        };
        needed(RuleId::RustToolchain, &path, cutoff, &evidence)
    };
    assert_eq!(ask(Vec::new()), None);
    assert_eq!(ask(vec![path.join("bin/rustc")]).as_deref(), Some("in_use"));
}

#[test]
fn a_version_is_named_only_as_itself() {
    assert!(names("channel = \"1.96.0\"", "1.96.0"));
    assert!(names(
        "cargo +nightly-2026-01-31 build",
        "nightly-2026-01-31"
    ));
    assert!(names("Install 1.96.0.", "1.96.0"));
    assert!(!names("1.96.01 11.96.0 1.96.0.1 2.1.96.0", "1.96.0"));
}

#[test]
fn pins_come_from_settings_and_tracked_files_and_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repository = home.join("repo");
    for (path, text) in [
        (".rustup/settings.toml", "default_toolchain = \"1.90.0-x\""),
        (
            ".volta/tools/user/platform.json",
            r#"{"runtime":"26.13.0"}"#,
        ),
        (
            ".volta/tools/user/packages/@o/codex.json",
            r#"{"node":"24.15.0"}"#,
        ),
        ("repo/deep/rust-toolchain.toml", "channel = \"1.96.0\""),
        (
            "repo/package.json",
            "{\n\"node\": \"22.5.0\",\n\"left-pad\": \"1.92.0\"\n}",
        ),
        ("repo/ci.sh", "RUST=1.91.0\ncargo +$RUST test"),
    ] {
        let path = home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(&repository)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = |repositories: &[PathBuf], recorded: &[PathBuf]| {
        pins(&home, repositories, recorded, Path::new("git"), deadline)
    };
    let text = read(std::slice::from_ref(&repository), &[]).unwrap();
    for version in ["1.90.0", "26.13.0", "24.15.0", "1.96.0", "22.5.0", "1.91.0"] {
        assert!(names(&text, version), "{version} in {text}");
    }
    assert!(!names(&text, "1.92.0"), "a dependency version is no pin");
    assert!(read(&[home.join("gone")], &[]).is_err());
    let away = PathBuf::from("/Volumes/aethyme-test-not-mounted/repo");
    assert!(read(&[], &[away]).unwrap_err().contains("not mounted"));
}

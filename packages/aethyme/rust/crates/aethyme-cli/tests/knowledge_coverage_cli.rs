//! `aethyme knowledge coverage` through the built router.
use crate::knowledge_delivery_fixture::{Fixture, git};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn coverage(root: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_aethyme"))
        .current_dir(root)
        .env_remove("AETHYME_KNOWLEDGE_K6")
        .env_remove("AETHYME_KNOWLEDGE_M0")
        .args(["knowledge", "coverage"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn counts_source_without_a_catalogue_and_ranks_by_merges_when_there_are_any() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for path in [
        "main.py",
        "src/lease.rs",
        "src/mirror/quota.rs",
        "tests/e2e.rs",
        "src/lease_test.go",
        "vendor/lib.c",
        "fixtures/data.py",
        "src/api.pb.go",
        "src/marked.ts",
        "README.md",
    ] {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "1\n").unwrap();
    }
    std::fs::write(
        root.join(".gitattributes"),
        "src/marked.ts linguist-generated\n",
    )
    .unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "source"]);

    let report: Value = serde_json::from_str(&coverage(root, &["--json"])).unwrap();
    let result = &report["result"];
    assert_eq!(result["source_files"], 3, "{report}");
    assert_eq!(result["covered_files"], 0);
    assert_eq!(result["percent"], 0.0);
    assert_eq!(result["source_lines"], 3);
    assert_eq!(result["catalogue"]["records"], 0);
    assert_eq!(result["reading_enabled"], false);
    for (reason, count) in [
        ("tests", 2),
        ("fixtures", 1),
        ("generated", 2),
        ("vendored", 1),
        ("not_code", 2),
    ] {
        assert_eq!(result["left_out"][reason], count, "{reason}: {report}");
    }
    assert_eq!(result["history"]["unit"], "commits");
    assert_eq!(result["history"]["examined"], 1);
    assert_eq!(result["areas_total"], 3);
    assert!(result["next_step"].as_str().unwrap().contains("publish"));
    assert!(result.get("text").is_none());

    git(root, &["checkout", "-qb", "topic"]);
    std::fs::write(root.join("src/lease.rs"), "2\n").unwrap();
    git(root, &["commit", "-qam", "lease"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["merge", "-q", "--no-ff", "-m", "merge", "topic"]);
    let report: Value = serde_json::from_str(&coverage(root, &["--json"])).unwrap();
    let history = &report["result"]["history"];
    assert_eq!(history["unit"], "merges", "{report}");
    assert_eq!(history["examined"], 1);
    assert_eq!(history["touching_source"], 1);
    assert_eq!(report["result"]["uncovered_areas"][0]["path"], "src");
    assert_eq!(report["result"]["uncovered_areas"][0]["changes"], 1);
    // Run from `src`: its own files only.
    let scoped = coverage(&root.join("src"), &["--json", "."]);
    let scoped: Value = serde_json::from_str(&scoped).unwrap();
    assert_eq!(scoped["result"]["source_files"], 2, "{scoped}");
    let text = coverage(&root.join("src"), &[]);
    assert!(
        text.contains("0 of 3 tracked source files (0.0%)"),
        "{text}"
    );
    assert!(text.lines().last().unwrap().starts_with("Next: "), "{text}");
    assert!(!root.join(".aethyme").exists(), "coverage is read only");
}

#[test]
fn counts_the_files_a_record_governs() {
    let fixture = Fixture::new(false);
    let report: Value = serde_json::from_str(&coverage(&fixture.repo, &["--json"])).unwrap();
    let result = &report["result"];
    // quota.rs, lease.rs and room.rs are governed; other.rs is not.
    assert_eq!(result["source_files"], 4, "{report}");
    assert_eq!(result["covered_files"], 3);
    assert_eq!(result["percent"], 75.0);
    assert_eq!(result["covered_lines"], 3);
    assert_eq!(result["percent_lines"], 75.0);
    assert_eq!(result["catalogue"]["records_with_paths"], 3);
    assert_eq!(result["history"]["touching_source"], 1);
    assert_eq!(result["history"]["touching_covered"], 1);
    assert_eq!(result["uncovered_areas"][0]["path"], "src");
    assert_eq!(result["uncovered_areas"][0]["files"], 1);
}

#[test]
fn odd_repositories_are_counted_or_refused_plainly() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .current_dir(root)
            .env_remove("AETHYME_KNOWLEDGE_M0")
            .args(["knowledge", "coverage", "--json"])
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
    };
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.rs"), "1\n").unwrap();
    std::fs::write(root.join("notes.txt"), "1\n").unwrap();
    git(root, &["add", "-A"]);
    // No commits yet.
    let report = run(&[]);
    assert_eq!(report["result"]["source_files"], 1, "{report}");
    assert_eq!(report["result"]["history"]["examined"], 0);

    let mistyped = run(&["scr"]);
    assert_eq!(mistyped["status"], "invalid", "{mistyped}");
    assert!(mistyped["detail"].as_str().unwrap().contains("directory"));

    // Both files in conflict: listed three times by Git, counted once.
    git(root, &["commit", "-qm", "base"]);
    for (branch, text) in [("one", "2\n"), ("two", "3\n")] {
        git(root, &["checkout", "-qb", branch, "main"]);
        std::fs::write(root.join("a.rs"), text).unwrap();
        std::fs::write(root.join("notes.txt"), text).unwrap();
        git(root, &["commit", "-qam", branch]);
    }
    let merged = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["merge", "-q", "one"])
        .output()
        .unwrap();
    assert!(!merged.status.success(), "{merged:?}");
    let report = run(&[]);
    assert_eq!(report["result"]["source_files"], 1, "{report}");
    assert_eq!(report["result"]["left_out"]["not_code"], 1);

    // Two names that are not UTF-8 and would read the same when replaced.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        for name in [b"\xfe.rs", b"\xff.rs"] {
            std::fs::write(root.join(std::ffi::OsStr::from_bytes(name)), "1\n2\n").unwrap();
        }
        git(root, &["add", "-A"]);
        let report = run(&[]);
        assert_eq!(report["result"]["source_files"], 3, "{report}");
        assert!(report["result"]["source_lines"].as_u64().unwrap() >= 5);
    }

    std::fs::create_dir_all(root.join(".aethyme/knowledge")).unwrap();
    std::fs::write(root.join(".aethyme/knowledge/manifest.json"), "{").unwrap();
    assert_eq!(run(&[])["status"], "unavailable");
}

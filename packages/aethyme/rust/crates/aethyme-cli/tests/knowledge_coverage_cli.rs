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

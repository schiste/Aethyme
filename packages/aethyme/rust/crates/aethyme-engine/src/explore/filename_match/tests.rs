use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::*;

const CHILD_REPO: &str = "AETHYME_TEST_FILENAME_REPO";

#[test]
fn scores_prefer_the_stem_then_the_file_name_then_the_path() {
    let rows = [
        ("src/grader.py", 20),
        ("src/grader_v2.py", 12),
        ("src/my_grader.py", 8),
        ("src/x.grader", 5),
        ("grader/main.py", 2),
        ("src/other.py", 0),
    ];
    for (path, expected) in rows {
        let (score, matched) = filename_match_score(path, &["grader".to_string()]);
        assert_eq!(score, expected, "{path}");
        assert_eq!(matched.is_empty(), expected == 0, "{path}");
    }
}

/// `rg` is looked up on `PATH`, so the matching runs in a child process whose
/// `PATH` holds a stand-in.
#[test]
fn listed_source_files_become_ranked_navigation_hints() {
    if let Some(repo) = std::env::var_os(CHILD_REPO) {
        return check_matches(Path::new(&repo));
    }
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let listing: String = [
        "suppliers_grader.py",
        "deep/nested/grader.py",
        "grader.py",
        "grader.md",
        "no_suffix",
        "unrelated.rs",
    ]
    .iter()
    .map(|file| format!("{}\n", repo.join(file).display()))
    .chain(["/elsewhere/grader.py\n".to_string(), "\n".to_string()])
    .collect();
    std::fs::write(dir.path().join("listing"), listing).unwrap();
    let script = dir.path().join("rg");
    std::fs::write(
        &script,
        format!("#!/bin/sh\n/bin/cat '{}/listing'\n", dir.path().display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "explore::filename_match::tests::listed_source_files_become_ranked_navigation_hints",
        ])
        .env(CHILD_REPO, &repo)
        .env("PATH", dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "the child ran the check: {said}");
}

fn check_matches(repo: &Path) {
    let terms = ["Suppliers".to_string(), "grader".to_string()];
    let items = filename_token_matches(repo, &terms, 9);
    let found: Vec<(&str, f64)> = items
        .iter()
        .map(|item| (item.target.as_str(), item.confidence))
        .collect();
    assert_eq!(
        found,
        [
            ("grader.py", 0.28),
            ("suppliers_grader.py", 0.38),
            ("deep/nested/grader.py", 0.28),
        ]
    );
    assert!(items.iter().all(|item| item.status == "navigation_hint"));
    assert_eq!(filename_token_matches(repo, &terms, 1).len(), 1);
    assert!(filename_token_matches(repo, &[], 9).is_empty());
    assert!(filename_token_matches(repo, &terms, 0).is_empty());
}

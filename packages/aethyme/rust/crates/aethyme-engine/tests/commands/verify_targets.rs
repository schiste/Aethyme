//! `verify-targets`: bounded source spans for Explore targets.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::fixture::{self, Fixture, fails, write};

fn sources() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("repo");
    write(
        &root,
        "svc.py",
        "import os\n\n@cached\n@traced\ndef load_invoice(raw):\n    return raw\n\nasync def other():\n    pass\n",
    );
    write(
        &root,
        "web.js",
        "// header\nexport default {\n  handle(req) {\n    const token = req.token;\n    return token;\n  },\n}\nconst after = 1;\n",
    );
    write(
        &root,
        "arrow.ts",
        "const a = 0;\nconst run = () => {\n  work();\n};\nconst b = 1;\n",
    );
    let numbered: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    write(&root, "edge/proxy.ts", &numbered);
    write(&root, "notes.txt", &numbered);
    write(&root, "empty.txt", "");
    // Present, so that only the directory rule can refuse it.
    write(&root, ".chau7/snippets.json", "{}\n");
    std::fs::write(root.join("blob.py"), [0xff, 0xfe, 0x00]).unwrap();
    write(dir.path(), "outside.py", "secret = 1\n");
    (dir, root)
}

fn target(path: &str, line: Option<u64>) -> Value {
    match line {
        Some(line) => json!({"path": path, "evidence": {"line_refs": [{"line": line}]}}),
        None => json!({"path": path}),
    }
}

fn verify(root: &std::path::Path, explore: &Value, extra: &[&str]) -> Value {
    let input = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(input.path(), explore.to_string()).unwrap();
    let mut args = vec![
        "verify-targets",
        "--repo",
        root.to_str().unwrap(),
        "--from",
        input.path().to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    fixture::json(&fixture::engine(&args))
}

fn span(report: &Value, index: usize) -> (u64, u64) {
    let span = &report["targets"][index]["line_span"];
    (
        span["start"].as_u64().unwrap_or_else(|| panic!("{report}")),
        span["end"].as_u64().unwrap(),
    )
}

#[test]
fn spans_follow_the_language_of_the_target() {
    let (_dir, root) = sources();
    let cases: [(&str, u64, (u64, u64)); 6] = [
        // Decorators belong to a Python definition, which ends at the next one.
        ("svc.py", 5, (3, 7)),
        // A brace block starts at its opening construct and closes with it.
        ("web.js", 4, (2, 7)),
        ("arrow.ts", 3, (2, 4)),
        // Edge and proxy scripts get a window, not a block.
        ("edge/proxy.ts", 10, (8, 20)),
        ("notes.txt", 10, (7, 18)),
        ("notes.txt", 1, (1, 9)),
    ];
    for (path, line, expected) in cases {
        let report = verify(&root, &json!({"answer": [target(path, Some(line))]}), &[]);
        assert_eq!(report["targets"][0]["status"], "verified_span", "{report}");
        assert_eq!(span(&report, 0), expected, "{path}:{line}");
        let lines = report["targets"][0]["lines"].as_array().unwrap();
        assert_eq!(lines.len() as u64, expected.1 - expected.0 + 1);
        assert_eq!(lines[0]["line"], expected.0);
    }
}

#[test]
fn a_target_without_line_refs_is_anchored_on_its_own_words() {
    let (_dir, root) = sources();
    let report = verify(
        &root,
        &json!({"answer": [{"path": "svc.py", "target": "svc.py::def load_invoice"}]}),
        &[],
    );
    assert_eq!(span(&report, 0), (3, 7), "{report}");
    assert_eq!(
        report["targets"][0]["lines"][2]["text"],
        "def load_invoice(raw):"
    );
    assert!(
        fixture::strings(&report["targets"][0]["matched_terms"]).contains(&"load_invoice"),
        "{report}"
    );
}

#[test]
fn unresolved_targets_say_why_and_show_no_source() {
    let (_dir, root) = sources();
    let outside = "target path is outside the repo, generated, or missing";
    for (path, note) in [
        ("../outside.py", outside),
        ("/etc/hosts", outside),
        ("missing.py", outside),
        (".chau7/snippets.json", outside),
        ("blob.py", "target file is not valid UTF-8"),
        ("empty.txt", "target file is empty"),
        (
            "notes.txt",
            "no source line matched the target label or request terms",
        ),
    ] {
        let item = json!({"path": path, "target": "zzqqx"});
        let report = verify(&root, &json!({"answer": [item]}), &[]);
        let found = &report["targets"][0];
        assert_eq!(found["status"], "unresolved", "{path}: {report}");
        assert_eq!(found["note"], note, "{path}");
        assert_eq!(found["lines"], json!([]), "{path}");
        assert!(found.get("line_span").is_none(), "{path}");
    }
}

#[cfg(unix)]
#[test]
fn links_are_followed_only_to_files_a_target_could_name() {
    use std::os::unix::fs::symlink;
    let (dir, root) = sources();
    write(&root, ".aethyme/state.txt", "zzqqx\n");
    write(&root, ".chau7/found.txt", "zzqqx\n");
    write(&root, "real.txt", "zzqqx\n");
    write(dir.path(), "beyond.txt", "zzqqx\n");
    symlink(root.join(".aethyme/state.txt"), root.join("state.txt")).unwrap();
    symlink(root.join(".chau7"), root.join("cache")).unwrap();
    symlink(dir.path().join("beyond.txt"), root.join("beyond.txt")).unwrap();
    symlink(root.join("real.txt"), root.join("alias.txt")).unwrap();
    for (path, status) in [
        ("state.txt", "unresolved"),
        ("cache/found.txt", "unresolved"),
        ("beyond.txt", "unresolved"),
        ("alias.txt", "verified_span"),
    ] {
        let item = json!({"path": path, "target": "zzqqx"});
        let report = verify(&root, &json!({"answer": [item]}), &[]);
        let found = &report["targets"][0];
        assert_eq!(found["status"], status, "{path}: {report}");
        assert_eq!(
            found["lines"] == json!([]),
            status == "unresolved",
            "{path}: {report}"
        );
    }
}

#[test]
fn the_line_budget_and_the_target_limit_are_reported_as_truncation() {
    let (_dir, root) = sources();
    let explore = json!({
        "request": {"raw": "proxy behaviour"},
        "answer": [target("notes.txt", Some(10)), target("edge/proxy.ts", Some(10)),
                   target("web.js", Some(4))],
    });
    let report = verify(&root, &explore, &["--max-lines", "4"]);
    // The request's word ranks the proxy first; the budget then ends the list.
    assert_eq!(report["targets"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(report["targets"][0]["path"], "edge/proxy.ts");
    assert_eq!(span(&report, 0), (8, 11));
    assert_eq!(report["omitted_targets"], 2);
    assert_eq!(report["truncated"], true);
    assert_eq!(report["limits"], json!({"max_targets": 2, "max_lines": 4}));

    let whole = verify(&root, &json!({"answer": [target("svc.py", Some(5))]}), &[]);
    assert_eq!(whole["truncated"], false, "{whole}");
    assert_eq!(whole["omitted_targets"], 0);
    assert_eq!(whole["total_line_count"], 5);
    assert_eq!(whole["schema_version"], "aethyme-verify-targets-v1");
}

#[test]
fn input_can_come_from_standard_input_with_the_current_directory() {
    let (_dir, root) = sources();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aethyme-engine-cli"))
        .args(["verify-targets", "--from", "-"])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let explore = json!({"answer": [target("svc.py", Some(5))]}).to_string();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(explore.as_bytes())
        .unwrap();
    let report = fixture::json(&child.wait_with_output().unwrap());
    assert_eq!(report["source"], "-");
    assert_eq!(report["targets"][0]["path"], "svc.py");
}

#[test]
fn bad_limits_and_bad_input_are_usage_errors() {
    let Fixture { root, .. } = &fixture::fragments("limits", &[("a.py", "x = 1\n")]);
    let file = root.join("a.py");
    let run = |repo: &str, extra: &[&str]| {
        let from = file.to_str().unwrap();
        let mut args = vec!["verify-targets", "--repo", repo, "--from", from];
        args.extend_from_slice(extra);
        fixture::engine(&args)
    };
    let repo = root.to_str().unwrap();
    for flag in ["--max-targets", "--max-lines"] {
        fails(
            &run(repo, &[flag, "0"]),
            2,
            &format!("{flag} must be greater than 0"),
        );
        fails(
            &run(repo, &[flag, "many"]),
            2,
            &format!("{flag} must be a number"),
        );
    }
    fails(
        &run(file.to_str().unwrap(), &[]),
        2,
        "--repo path is not a directory",
    );
    fails(&run("/nonexistent-aethyme", &[]), 1, "canonicalize --repo");
    fails(&run(repo, &[]), 2, "parse --from JSON");
}

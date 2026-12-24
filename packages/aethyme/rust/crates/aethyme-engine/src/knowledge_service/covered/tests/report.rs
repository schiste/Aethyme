//! The coverage report on real checkouts: what is counted, what is left out,
//! how history ranks the gaps, and what the command refuses.
use super::super::*;
use crate::knowledge_service::test_support::*;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

/// Six source files (one a link, one deleted from disk) and one of each kind
/// that is left out, with two records and rules for `src/`.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, root) = repo(&[
        ("NOTES.md", NOTES),
        ("README.md", "readme\n"),
        (
            ".gitattributes",
            "gen.rs linguist-generated\nthird.rs linguist-vendored=true\n",
        ),
        ("src/a.rs", "1\n2\n3\n"),
        ("src/lib/b.rs", "no newline"),
        ("app/c.py", "1\n2\n"),
        ("main.rs", "m\n"),
        ("gone.rs", "g\n"),
        ("gen.rs", "g\n"),
        ("third.rs", "t\n"),
        ("tests/t.rs", "t\n"),
        ("vendor/v.c", "v\n"),
        ("fixtures/f.py", "f\n"),
        ("dist/d.js", "d\n"),
    ]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.rs", root.join("src/z.rs")).unwrap();
    git(&root, &["add", "src"]);
    git(&root, &["commit", "-q", "--amend", "--no-edit"]);
    for (files, message) in [
        (&[("app/c.py", "1\n2\n#\n")][..], "app"),
        (
            &[("app/c.py", "1\n2\n"), ("src/a.rs", "1\n2\n4\n")][..],
            "both",
        ),
    ] {
        for (path, text) in files {
            write(&root, path, text);
            git(&root, &["add", path]);
        }
        git(&root, &["commit", "-qm", message]);
    }
    std::fs::remove_file(root.join("gone.rs")).unwrap();
    let ids = curate(&root, &selection());
    let mut governs = json!({"absent_record":{"paths":["main.rs"]}});
    governs[&ids[0]] = json!({"paths":["src/"]});
    governs[&ids[1]] = json!({"gates":["test"]});
    write(
        &root,
        ".aethyme/knowledge/delivery.json",
        &json!({"schema_version":1,"governs":governs}).to_string(),
    );
    (dir, root)
}

#[test]
#[cfg(unix)]
fn counts_lines_exclusions_history_and_ranks_the_gaps() {
    if !isolated(
        &name("counts_lines_exclusions_history_and_ranks_the_gaps"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    let result = report(&root, &[]).unwrap();
    assert_eq!(result["source_files"], 6);
    assert_eq!(result["covered_files"], 3);
    assert_eq!(result["percent"], 50.0);
    assert_eq!(result["source_lines"], 7);
    assert_eq!(result["covered_lines"], 4);
    assert_eq!(result["percent_lines"], 57.1);
    assert_eq!(
        result["catalogue"],
        json!({"records":2,"records_with_paths":1})
    );
    assert_eq!(result["reading_enabled"], true);
    assert_eq!(
        result["left_out"],
        json!({"tests":1,"fixtures":1,"generated":2,"vendored":2,"not_code":3})
    );
    assert_eq!(
        result["history"],
        json!({"available":true,"unit":"commits","limit":200,"examined":3,
            "touching_source":3,"touching_covered":2,"percent":66.6})
    );
    assert_eq!(
        result["uncovered_areas"],
        json!([{"path":"app","files":1,"lines":2,"changes":3},
            {"path":".","files":2,"lines":1,"changes":1}])
    );
    assert_eq!(result["areas_total"], 2);
    assert!(
        result["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Tie a record to `app` in .aethyme/knowledge/delivery.json")
    );

    let text = render::text(&result);
    for line in [
        "Knowledge coverage: 3 of 6 tracked source files (50.0%), 4 of 7 lines (57.1%).",
        "Catalogue: 2 records, 1 tied to paths. Reading is on.",
        "Left out: 1 tests, 1 fixtures, 2 generated, 2 vendored, 3 not code.",
        "Recent changes: 2 of 3 that touched source also touched a covered file (66.6%); read the last 3 first-parent commits, limit 200.",
        "Uncovered areas, most changed first (2 of 2):",
        "  commits  files    lines  directory",
        "        3      1        2  app",
        "        1      2        1  .",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}\n{text}");
    }

    let scoped = report(&root, &["src".into()]).unwrap();
    assert_eq!(scoped["source_files"], 3);
    assert_eq!(scoped["percent"], 100.0);
    assert_eq!(scoped["directories"], json!(["src"]));
    assert_eq!(scoped["uncovered_areas"], json!([]));
    assert_eq!(
        scoped["next_step"],
        "Every source file is covered. Refresh records when their sources change."
    );
    assert!(!render::text(&scoped).contains("Uncovered areas"));
    assert_eq!(
        report(&root, &["main.rs".into()]).unwrap()["source_files"],
        1
    );
    for wrong in ["sr", "nowhere"] {
        assert_eq!(report(&root, &[wrong.into()]), Err("no_such_directory"));
    }

    write(&root, ".aethyme/knowledge/delivery.json", "{}");
    assert_eq!(report(&root, &[]), Err("invalid"));
}

#[test]
fn merges_are_the_unit_of_change_where_there_are_any() {
    if !isolated(
        &name("merges_are_the_unit_of_change_where_there_are_any"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = repo(&[("a.rs", "a\n")]);
    git(&root, &["checkout", "-q", "-b", "side"]);
    write(&root, "b/b.rs", "b\n");
    commit(&root, "side");
    git(&root, &["checkout", "-q", "main"]);
    git(&root, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let result = report(&root, &[]).unwrap();
    assert_eq!(result["history"]["unit"], "merges");
    assert_eq!(result["history"]["examined"], 1);
    assert_eq!(result["history"]["touching_source"], 1);
    assert_eq!(result["history"]["percent"], 0.0);
    assert_eq!(result["catalogue"]["records"], 0);
    assert_eq!(result["uncovered_areas"][0]["path"], "b");
    assert!(
        result["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Write a short note about `b` and publish it")
    );
}

#[test]
fn a_checkout_without_commits_or_source_says_so() {
    if !isolated(&name("a_checkout_without_commits_or_source_says_so"), &[]) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    write(dir.path(), "README.md", "only prose\n");
    git(dir.path(), &["add", "README.md"]);
    let result = report(dir.path(), &[]).unwrap();
    assert_eq!(result["history"]["available"], false);
    assert_eq!(result["percent"], 0.0);
    assert_eq!(result["reading_enabled"], false);
    assert_eq!(
        result["next_step"],
        "No tracked source files were found, so there is nothing to cover yet."
    );
    let text = render::text(&result);
    assert!(text.contains("Reading is off."));
    assert!(text.contains("Recent changes: no commit history could be read."));

    let plain = tempfile::tempdir().unwrap();
    assert_eq!(report(plain.path(), &[]), Err("unavailable"));
}

#[test]
#[cfg(unix)]
fn the_command_reads_directories_from_where_it_runs() {
    if !isolated(
        &name("the_command_reads_directories_from_where_it_runs"),
        ALL,
    ) {
        return;
    }
    let (dir, root) = fixture();
    std::env::set_current_dir(root.join("src")).unwrap();
    let run = |args: &[&str]| {
        let args: Vec<String> = std::iter::once("coverage")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect();
        command(&args)
    };
    let nested = run(&["./lib", "--json"]);
    assert_eq!(nested["status"], "ok");
    assert_eq!(nested["result"]["directories"], json!(["src/lib"]));
    assert_eq!(nested["result"]["source_files"], 1);
    assert!(nested["result"].get("text").is_none());
    let here = run(&["."]);
    assert_eq!(here["result"]["directories"], json!(["src"]));
    assert!(
        here["result"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Knowledge coverage: 3 of 3")
    );
    for wrong in ["..", "/etc", "--all"] {
        assert_eq!(run(&[wrong]), error("invalid"), "{wrong}");
    }
    let unknown = run(&["absent"]);
    assert_eq!(unknown["status"], "invalid");
    assert_eq!(
        unknown["detail"],
        "No tracked file is under a named directory. Check the spelling."
    );
    write(&root, ".aethyme/knowledge/delivery.json", "[");
    assert_eq!(run(&[]), error("invalid"));
    std::env::set_current_dir(dir.path()).unwrap();
    assert_eq!(run(&[]), error("unavailable"));
}

//! Engine CLI commands that build the repository map or write the store.

use super::fixture::*;

#[test]
fn argument_errors_name_the_problem_and_exit_non_zero() {
    fails(&engine(&[]), 1, "missing command");
    fails(
        &engine(&["frobnicate"]),
        1,
        "unsupported command: frobnicate",
    );
    fails(&engine(&["inspect"]), 1, "missing required option: --repo");
    for flags in [
        &["--no-fragments"][..],
        &["--no-fragments", "--from-fragments"][..],
    ] {
        let mut args = vec!["inspect"];
        args.extend_from_slice(flags);
        fails(&engine(&args), 1, "--no-fragments is no longer supported");
    }
    for flag in ["-V", "--version"] {
        let version = ok(&engine(&[flag]));
        assert!(version.starts_with("aethyme-engine-cli "), "{version}");
        assert!(version.contains(" build_date="), "{version}");
    }
    fails(&engine(&["explore"]), 2, "missing required option: ");
    fails(
        &engine(&[
            "explore",
            "--repo",
            "/nonexistent-aethyme",
            "--request",
            "x",
        ]),
        2,
        "--repo path is not a directory",
    );
    fails(
        &engine(&["verify-targets"]),
        2,
        "missing required option: --from",
    );
    fails(
        &engine(&["verify-targets", "--from", "/nonexistent-aethyme.json"]),
        1,
        "read --from /nonexistent-aethyme.json",
    );
}

#[test]
fn map_commands_print_the_map_at_the_requested_detail() {
    let repo = unindexed();
    let path = repo.path();

    let full = json(&engine(&["inspect", "--repo", path]));
    for key in [
        "directories",
        "files",
        "classes",
        "functions",
        "docs",
        "configs",
        "symbols",
        "edges",
        "risk_flags",
    ] {
        assert!(full[key].is_array(), "{key}: {full}");
    }
    assert!(full["files"].to_string().contains("src/auth/token.py"));
    assert!(full["classes"].to_string().contains("TokenLoader"));
    assert!(!full["graph"]["nodes"].as_array().unwrap().is_empty());
    assert!(!full["graph"]["edges"].as_array().unwrap().is_empty());

    let structure = json(&engine(&["inspect", "--repo", path, "--mode", "structure"]));
    let file = structure["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "src/auth/token.py")
        .unwrap_or_else(|| panic!("{structure}"));
    assert_eq!(file["role"], "source");
    assert_eq!(file["area_id"], "area:cmdrepo:src");
    assert_eq!(structure["snapshot"]["file_count"], 5);
    assert!(structure.get("functions").is_none(), "{structure}");

    let brief = json(&engine(&["inspect", "--repo", path, "--mode", "brief"]));
    assert_eq!(brief["snapshot"], structure["snapshot"]);
    assert_eq!(brief["entrypoints"], structure["entrypoints"]);
    assert!(brief.get("files").is_none(), "{brief}");
    fails(
        &engine(&["inspect", "--repo", path, "--mode", "verbose"]),
        1,
        "unsupported inspect mode: verbose",
    );

    for extra in [&[][..], &["--from-fragments"][..]] {
        let mut args = vec!["build-profile", "--repo", path];
        args.extend_from_slice(extra);
        let profile = json(&engine(&args));
        assert_eq!(profile["counts"]["repo_files"], 5, "{profile}");
        assert!(
            !profile["stages"].as_array().unwrap().is_empty(),
            "{profile}"
        );
    }
    let warmed = engine(&["warm", "--repo", path, "--from-fragments"]);
    ok(&warmed);
    assert!(stderr(&warmed).contains("map cached"));
    assert!(
        !repo.root.join(".aethyme/graph_store.redb").exists(),
        "map commands write no store"
    );
}

#[test]
fn index_writes_the_store_and_snippets_in_every_durability_mode() {
    let repo = unindexed();
    let path = repo.path();
    let store = repo.root.join(".aethyme/graph_store.redb");

    let first = engine(&["index", "--repo", path, "--profile", "--compact"]);
    ok(&first);
    let log = stderr(&first);
    for line in [
        "Map built:",
        "  repositories: 1",
        "0 errors (of 5 total)",
        "  compacted: ",
        "[profile] index: ",
        "redb_commit=",
        "[profile]   map_build.* :",
    ] {
        assert!(log.contains(line), "{line:?} in {log}");
    }
    assert!(store.is_file());
    let snippets: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo.root.join(".chau7/snippets.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(snippets["version"], 1);
    assert!(
        snippets["snippets"]
            .to_string()
            .contains("aethyme-explore-overview")
    );

    std::fs::remove_file(&store).unwrap();
    let fast = engine(&["index", "--repo", path, "--disposable-fast"]);
    ok(&fast);
    assert!(
        stderr(&fast).contains("disposable-fast"),
        "{}",
        stderr(&fast)
    );
    assert!(!stderr(&fast).contains("[profile]"), "{}", stderr(&fast));
    assert!(store.is_file(), "the staged store is published");
    assert!(
        !repo
            .root
            .join(".aethyme/graph_store.redb.indexing")
            .exists()
    );
    let node = json(&engine(&[
        "graph-node",
        "--repo",
        path,
        "--target",
        "src/auth/token.py",
    ]));
    assert_eq!(node["kind"], "file");
}

#[test]
fn fact_and_dead_code_commands_report_the_scope() {
    let repo = unindexed();
    let path = repo.path();

    let facts = json(&engine(&[
        "facts-public-functions",
        "--repo",
        path,
        "--scope",
        "src/auth",
    ]));
    let names: Vec<&str> = facts
        .as_array()
        .unwrap()
        .iter()
        .map(|fact| fact["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["load_token", "orphan_helper"]);

    let usage = json(&engine(&[
        "facts-function-usage",
        "--repo",
        path,
        "--target",
        "load_token",
        "--boundary",
        "src/auth",
        "--roots",
        "src, ,",
    ]));
    assert_eq!(usage["function"]["name"], "load_token", "{usage}");
    assert!(
        usage["external_callers"].to_string().contains("handler"),
        "{usage}"
    );
    fails(
        &engine(&[
            "facts-function-usage",
            "--repo",
            path,
            "--target",
            "absent",
            "--boundary",
            "src/auth",
        ]),
        1,
        "function fact not found for target: absent",
    );

    let dead = json(&engine(&[
        "analyze-dead-code",
        "--repo",
        path,
        "--scope",
        "src/auth",
        "--roots",
        "src, ",
    ]));
    assert!(
        dead["candidates"].to_string().contains("orphan_helper"),
        "{dead}"
    );
}

#[test]
fn prompt_appends_the_requested_subsystem() {
    let repo = unindexed();
    let path = repo.path();

    let plain = ok(&engine(&["prompt", "--repo", path]));
    assert!(
        plain.starts_with("Explain this repository\n\nRepository path: "),
        "{plain}"
    );
    assert!(plain.contains("## Navigation Context"), "{plain}");

    let focused = ok(&engine(&[
        "prompt",
        "--repo",
        path,
        "--task",
        "Audit tokens",
        "--focus",
        "docs",
        "--subsystem",
        "src/auth/",
    ]));
    assert!(focused.starts_with("Audit tokens\n"), "{focused}");
    assert!(
        focused.contains("### Architecture Docs\n- `docs/architecture.md`"),
        "{focused}"
    );
    assert!(
        focused.contains("## Subsystem Detail: `src/auth/`\n\n**Files:** 1"),
        "{focused}"
    );
}

#[test]
fn workspace_commands_read_each_repository() {
    let first = fragments(
        "first",
        &[("lib/shared.py", "def shared():\n    return 1\n")],
    );
    let second = fragments(
        "second",
        &[(
            "app/main.py",
            "class App:\n    def run(self):\n        return 2\n",
        )],
    );
    let repos = format!("{},{}", first.path(), second.path());

    let graph = json(&engine(&["workspace-inspect", "--repos", &repos]));
    let found = graph["repos"].as_array().unwrap();
    assert_eq!(found.len(), 2, "{graph}");
    assert_eq!(found[0]["name"], "first");
    assert_eq!(found[0]["files"], 1);
    assert_eq!(found[0]["functions"], 1);
    assert_eq!(found[1]["name"], "second");
    assert_eq!(found[1]["classes"], 1);

    let radius = json(&engine(&[
        "workspace-blast-radius",
        "--repos",
        &repos,
        "--repo",
        "absent",
        "--file",
        "lib/shared.py",
    ]));
    assert_eq!(radius, serde_json::json!([]));
    let missing = format!("{},{}/absent", first.path(), first.path());
    fails(&engine(&["workspace-inspect", "--repos", &missing]), 1, "");
}

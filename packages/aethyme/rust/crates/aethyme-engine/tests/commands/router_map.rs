//! `aethyme repo`, `facts`, `intents` and `analyze`: the engine library's
//! front ends over the repository map, driven through the router binary.

use super::fixture::*;

#[test]
fn repo_commands_report_the_map_and_engine_state() {
    let repo = unindexed();
    let path = repo.path();

    let ingest = ok(&router(&["repo", "ingest", path]));
    assert!(ingest.contains("Repository: cmdrepo\n"), "{ingest}");
    assert!(ingest.contains("Files: 5\n"), "{ingest}");
    assert!(ingest.contains("Graph store: missing"), "{ingest}");
    let warm = ok(&router(&["repo", "warm", path]));
    assert!(
        warm.contains(&format!("Map cache warmed for {path}")),
        "{warm}"
    );

    let full = ok(&router(&["repo", "inspect", path]));
    for line in [
        "Languages: markdown, python, toml\n",
        "Top-level directories: docs, src\n",
        "Files: ",
        "Symbols: ",
        "Edges: ",
        "Signals:\n- ",
    ] {
        assert!(full.contains(line), "{line:?} in {full}");
    }
    let brief = ok(&router(&["repo", "inspect", path, "--mode", "brief"]));
    assert!(brief.contains("Files: 5\n"), "{brief}");
    assert!(brief.contains("Key configs: pyproject.toml\n"), "{brief}");
    assert!(!brief.contains("Symbols: "), "{brief}");
    let structure = json(&router(&[
        "repo",
        "inspect",
        path,
        "--mode",
        "structure",
        "--json-output",
    ]));
    assert_eq!(structure["snapshot"]["file_count"], 5);
    fails(
        &router(&["repo", "inspect", path, "--mode", "verbose"]),
        1,
        "unsupported inspect mode: verbose",
    );
    fails(
        &router(&["repo", "warm"]),
        1,
        "usage: aethyme repo warm <repo_path>",
    );
    fails(
        &router(&["repo", "ingest", "/nonexistent-aethyme"]),
        1,
        "repository path is not a directory",
    );

    let info = json(&router(&[
        "repo",
        "engine-info",
        "--repo",
        path,
        "--json-output",
    ]));
    assert_eq!(info["ready"], false, "{info}");
    assert_eq!(info["graph_store_present"], false);
    assert_eq!(info["daemon_running"], false);
    fails(
        &router(&["repo", "engine-info", "--repo", path, "--check"]),
        1,
        "engine not ready: graph store missing",
    );

    ok(&engine(&["index", "--repo", path]));
    // A pidfile naming a live process (this one) reads as a running daemon.
    let banner = ok(&router(&["--version"]));
    let identity = banner
        .trim()
        .strip_prefix("aethyme ")
        .and_then(|rest| rest.split(" build_date=").next())
        .unwrap_or_else(|| panic!("{banner}"));
    let pidfile = aethyme_engine::daemon::pidfile_path_for_identity(&repo.root, identity);
    std::fs::write(&pidfile, std::process::id().to_string()).unwrap();
    let ready = ok(&router(&["repo", "engine-info", "--repo", path, "--check"]));
    assert!(ready.contains("Graph store: present ("), "{ready}");
    assert!(ready.contains("Daemon: running\n"), "{ready}");
    assert!(ready.contains("Ready: yes\n"), "{ready}");
    let ingest = ok(&router(&["repo", "ingest", path]));
    assert!(ingest.contains("Graph store: present\n"), "{ingest}");
}

#[test]
fn facts_commands_list_functions_and_their_callers() {
    let repo = unindexed();
    let path = repo.path();
    let public = |extra: &[&str]| {
        let mut args = vec![
            "facts",
            "public-functions",
            "--repo",
            path,
            "--scope",
            "src/auth",
        ];
        args.extend_from_slice(extra);
        router(&args)
    };

    let text = ok(&public(&[]));
    assert!(text.contains("- src/auth/token.py::load_token ["), "{text}");
    assert!(!text.contains("::load ["), "methods are opt-in: {text}");
    let all = json(&public(&["--include-methods", "--json-output"]));
    assert!(all.to_string().contains("\"load\""), "{all}");

    let usage = [
        "facts",
        "function-usage",
        "--repo",
        path,
        "--target",
        "load_token",
        "--boundary",
        "src/auth",
        "--roots",
        "src, ,",
    ];
    let text = ok(&router(&usage));
    assert!(text.contains("Function: "), "{text}");
    assert!(text.contains("Boundary: src/auth"), "{text}");
    assert!(text.contains("External callers:\n- "), "{text}");
    let mut as_json = usage.to_vec();
    as_json.push("--json-output");
    assert!(json(&router(&as_json))["external_callers"].is_array());

    let help = ok(&router(&["facts", "function-usage", "--help"]));
    assert!(
        help.contains("aethyme facts function-usage --repo <path>"),
        "{help}"
    );
    fails(&router(&["facts"]), 2, "missing facts subcommand");
    fails(
        &router(&["facts", "bogus", "--repo", path]),
        2,
        "unsupported facts subcommand: bogus",
    );
    fails(
        &router(&["facts", "public-functions"]),
        1,
        "usage: aethyme facts public-functions",
    );
    fails(
        &router(&["facts", "public-functions", "--repo", path]),
        1,
        "usage: aethyme facts public-functions --repo <path> --scope <prefix>",
    );
    for missing in [&["--boundary", "src"][..], &["--target", "load_token"][..]] {
        let mut args = vec!["facts", "function-usage", "--repo", path];
        args.extend_from_slice(missing);
        fails(&router(&args), 1, "usage: aethyme facts function-usage");
    }
    fails(
        &router(&[
            "facts",
            "public-functions",
            "--repo",
            "/nonexistent-aethyme",
        ]),
        1,
        "repository path is not a directory",
    );
}

#[test]
fn analyze_dead_code_formats_agree_and_state_their_size() {
    let repo = unindexed();
    let path = repo.path();
    let run = |extra: &[&str]| {
        let mut args = vec![
            "analyze",
            "dead-code",
            "--repo",
            path,
            "--scope",
            "src/auth",
        ];
        args.extend_from_slice(extra);
        router(&args)
    };

    let summary = ok(&run(&[]));
    for line in [
        "Analyzer: ",
        "Scope: src/auth",
        "Candidates: ",
        "- src/auth/token.py::orphan_helper [",
    ] {
        assert!(summary.contains(line), "{line:?} in {summary}");
    }

    let text = ok(&run(&["--json-output", "--roots", "src, ,docs"]));
    let full: serde_json::Value = serde_json::from_str(&text).unwrap();
    let observed = &full["command_observability"];
    assert_eq!(observed["command"], "analyze dead-code", "{full}");
    assert_eq!(observed["output_format"], "full-json");
    assert_eq!(observed["roots"], serde_json::json!(["src", "docs"]));
    assert_eq!(observed["include_methods"], false);
    assert_eq!(observed["index_freshness"]["graph_store_present"], false);
    for size in [
        &observed["output_size_bytes"],
        &full["observability"]["output_size_bytes"],
    ] {
        let size = size.as_u64().unwrap() as usize;
        assert!(
            size.abs_diff(text.trim_end().len()) <= 16,
            "{size} vs {}",
            text.len()
        );
    }
    assert_eq!(
        json(&run(&["--format", "full-json"]))["analyzer"],
        full["analyzer"]
    );

    let eval = json(&run(&["--format", "eval-json"]));
    let unused: Vec<&str> = eval["unused_functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["function_name"].as_str().unwrap())
        .collect();
    assert!(unused.contains(&"orphan_helper"), "{eval}");
    assert!(
        !unused.contains(&"load_token"),
        "a used function is not unused: {eval}"
    );
    assert!(eval["excluded_functions"].is_array());
    assert!(eval.get("observability").is_none(), "{eval}");
    let observed = json(&run(&[
        "--format",
        "eval-json",
        "--show-observability",
        "--include-methods",
    ]));
    assert_eq!(
        observed["observability"]["output_format"], "eval-json",
        "{observed}"
    );
    assert_eq!(observed["observability"]["include_methods"], true);
    assert!(
        observed["observability"]["output_size_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
}

#[test]
fn analyze_and_intents_reject_what_they_do_not_support() {
    let repo = unindexed();
    let path = repo.path();

    let help = ok(&router(&["analyze", "dead-code", "--help"]));
    assert!(
        help.contains("aethyme analyze dead-code --repo <path>"),
        "{help}"
    );
    fails(&router(&["analyze"]), 2, "missing analyze subcommand");
    fails(
        &router(&["analyze", "bogus"]),
        2,
        "unsupported analyze subcommand: bogus",
    );
    fails(
        &router(&["analyze", "dead-code"]),
        1,
        "usage: aethyme analyze dead-code",
    );
    fails(
        &router(&["analyze", "dead-code", "--repo", path]),
        1,
        "--scope <prefix>",
    );
    fails(
        &router(&[
            "analyze",
            "dead-code",
            "--repo",
            "/nonexistent-aethyme",
            "--scope",
            "src",
        ]),
        1,
        "repository path is not a directory",
    );
    let scoped = ["analyze", "dead-code", "--repo", path, "--scope", "src"];
    for (flag, value, message) in [
        ("--boundary", "repo", "unsupported --boundary: repo"),
        ("--format", "xml", "unsupported --format: xml"),
    ] {
        let mut args = scoped.to_vec();
        args.extend_from_slice(&[flag, value]);
        fails(&router(&args), 2, message);
    }

    let catalog = json(&router(&["intents"]));
    assert!(catalog["modes"].is_array(), "{catalog}");
    let requested = json(&router(&["intents", "--request", "who calls \"x\"?"]));
    assert_eq!(requested["request"]["raw"], "who calls \"x\"?");
    assert_eq!(
        requested["selection_status"],
        "default_available_choose_specialized_when_clear"
    );
    assert_eq!(requested["modes"], catalog["modes"]);
    assert_eq!(json(&router(&["intents", "--request", ""])), catalog);
    fails(
        &router(&["intents", "--format", "yaml"]),
        1,
        "Unsupported intents format: yaml",
    );
}

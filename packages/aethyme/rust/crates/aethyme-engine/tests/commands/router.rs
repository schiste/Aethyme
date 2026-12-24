//! `aethyme graph`, `task` and `query`: the engine library's front ends over
//! the graph store, driven through the router binary.

use super::fixture::*;

#[test]
fn graph_commands_render_text_and_ordered_json() {
    let repo = indexed();
    let path = repo.path();

    let node = ok(&router(&["graph", "node", path, "src/auth/token.py"]));
    for line in [
        "ID: file:cmdrepo:src/auth/token.py\n",
        "Kind: file\n",
        "Path: src/auth/token.py\n",
        "Area: ",
        "Language: python\n",
        "Confidence: ",
    ] {
        assert!(node.contains(line), "{line:?} in {node}");
    }
    let raw = ok(&router(&[
        "graph",
        "node",
        path,
        "src/auth/token.py",
        "--json",
    ]));
    assert!(
        raw.starts_with("{\n  \"id\": "),
        "engine field order: {raw}"
    );

    let callers = ok(&router(&["graph", "callers", path, "load_token"]));
    assert!(
        callers.starts_with("Target: load_token\nRelation: callers\n"),
        "{callers}"
    );
    assert!(
        callers.contains("- src/web/handler.py (function, calls, conf="),
        "{callers}"
    );
    for relation in ["children", "parents", "callees", "docs", "configs"] {
        let view = json(&router(&[
            "graph",
            relation,
            path,
            "src/auth/token.py",
            "--json-output",
        ]));
        assert_eq!(view["relation"], relation, "{view}");
    }

    let expand = ok(&router(&["graph", "expand", path, "src/auth/token.py"]));
    assert!(expand.starts_with("Target: "), "{expand}");
    assert!(expand.contains("\nPath: src/auth/token.py\n"), "{expand}");
    assert!(expand.contains("\nChildren:\n- "), "{expand}");
    let expanded = json(&router(&["graph", "expand", path, "load_token", "--json"]));
    assert!(
        expanded["callers"].to_string().contains("handle_request"),
        "{expanded}"
    );

    let overview = ok(&router(&["graph", "overview", path]));
    for line in [
        "Repository: cmdrepo\n",
        "Signals:\n- ",
        "Code Areas:\n- ",
        "Overview Docs:\n- ",
    ] {
        assert!(overview.contains(line), "{line:?} in {overview}");
    }
    let overview_json = json(&router(&["graph", "overview", "--repo", path, "--json"]));
    assert_eq!(overview_json["repo"], "cmdrepo");

    let help = ok(&router(&["graph", "node", "--help"]));
    assert!(
        help.contains("usage: aethyme graph overview <repo_path> [--json"),
        "{help}"
    );
}

#[test]
fn graph_usage_errors_exit_two_and_missing_targets_exit_one() {
    let repo = indexed();
    let path = repo.path();

    fails(
        &router(&["graph", "nodez", path]),
        2,
        "unsupported graph subcommand: nodez",
    );
    fails(
        &router(&["graph", "node"]),
        2,
        "usage: aethyme graph node <repo_path> <target>",
    );
    fails(
        &router(&["graph", "node", path]),
        2,
        "usage: aethyme graph node <repo_path> <target>",
    );
    // The exit codes of these two are not asserted: they differ from the
    // other usage errors.
    for (extra, message) in [
        ("b", "expected at most 2 positional argument(s)"),
        ("--bogus", "unknown flag --bogus"),
    ] {
        let refused = router(&["graph", "node", path, "a", extra]);
        assert!(!refused.status.success(), "{}", stdout(&refused));
        assert!(stderr(&refused).contains(message), "{}", stderr(&refused));
    }
    fails(
        &router(&["graph", "node", "/nonexistent-aethyme", "a"]),
        1,
        "repository path is not a directory: /nonexistent-aethyme",
    );
    for command in ["node", "expand", "callers"] {
        fails(
            &router(&["graph", command, path, "no_such_node"]),
            1,
            "node not found: no_such_node",
        );
    }
    let bare = unindexed();
    fails(&router(&["graph", "overview", bare.path()]), 1, "");
}

#[test]
fn task_commands_render_each_view() {
    let repo = indexed();
    let path = repo.path();
    let task = "Update load_token flow";
    let run = |command: &str, extra: &[&str]| {
        let mut args = vec!["task", command, "--repo", path, "--task", task];
        args.extend_from_slice(extra);
        router(&args)
    };

    for command in ["pack", "context"] {
        let text = ok(&run(command, &[]));
        assert!(
            text.starts_with(&format!("Task: {task}\n")),
            "{command}: {text}"
        );
        for line in [
            "Anchors:\n- ",
            "Navigation order:\n- ",
            "Confidence: anchor=",
            "Caps: max_anchors=",
        ] {
            assert!(text.contains(line), "{command}: {line:?} in {text}");
        }
        let pack = json(&run(command, &["--json-output"]));
        assert_eq!(pack["task"]["raw"], task);
    }
    let compact = ok(&run("context", &["--json-output", "--content-budget", "7"]));
    assert!(compact.contains("\"content_budget\": 7, "), "{compact}");
    assert_eq!(compact.lines().count(), 1, "{compact}");
    assert!(ok(&run("pack", &["--json-output"])).starts_with("{\n  \"task\": "));

    let anchors = ok(&run("anchors", &[]));
    assert!(
        anchors.starts_with(&format!("Task: {task}\n- ")),
        "{anchors}"
    );
    assert!(anchors.contains("load_token"), "{anchors}");
    let scope = ok(&run("scope", &[]));
    assert!(scope.contains("In-scope files:\n- "), "{scope}");
    let next = ok(&run("next", &[]));
    assert!(next.contains("\nRelation: "), "{next}");
    for command in ["anchors", "scope", "next"] {
        let view = json(&run(command, &["--json-output"]));
        assert!(view.is_object(), "{command}: {view}");
    }

    let expanded = ok(&router(&[
        "task",
        "expand",
        "--repo",
        path,
        "--node",
        "load_token",
    ]));
    assert!(expanded.starts_with("Node: load_token\n"), "{expanded}");
    assert!(expanded.contains("Impact:\n- "), "{expanded}");
    let expanded = json(&router(&[
        "task",
        "expand",
        "--repo",
        path,
        "--node",
        "load_token",
        "--json-output",
    ]));
    assert_eq!(expanded["node"], "load_token");

    let explain = ok(&router(&["task", "explain", "--repo", path]));
    assert!(
        explain.starts_with("Task: Explain this repo\nLanguages: markdown, python, toml\n"),
        "{explain}"
    );
    assert!(explain.contains("README: README.md\n"), "{explain}");
    assert!(explain.contains("\nNavigation order:\n- "), "{explain}");
}

#[test]
fn task_usage_errors_name_what_is_missing() {
    let repo = indexed();
    let path = repo.path();

    let help = ok(&router(&["task", "--help"]));
    assert_eq!(help.matches("--repo <path>").count(), 7, "{help}");
    fails(&router(&["task"]), 2, "missing task subcommand");
    fails(
        &router(&["task", "bogus", "--repo", path]),
        2,
        "unsupported task subcommand: bogus",
    );
    fails(
        &router(&["task", "pack"]),
        1,
        "usage: aethyme task pack --repo <path>",
    );
    fails(
        &router(&["task", "scope", "--repo", path]),
        1,
        "--task <text>",
    );
    fails(
        &router(&["task", "expand", "--repo", path]),
        1,
        "--node <target>",
    );
    fails(
        &router(&["task", "pack", "--repo", "/nonexistent-aethyme"]),
        1,
        "repository path is not a directory: /nonexistent-aethyme",
    );
}

#[test]
fn query_commands_print_one_line_per_result() {
    let repo = indexed();
    let path = repo.path();

    let symbols = ok(&router(&["query", "symbol", path, "load_token"]));
    assert!(symbols.contains("- load_token ("), "{symbols}");
    assert!(
        symbols.contains(") at src/auth/token.py:5 [score="),
        "{symbols}"
    );
    let symbols = json(&router(&[
        "query",
        "symbol",
        path,
        "load_token",
        "--json-output",
    ]));
    assert_eq!(symbols[0]["name"], "load_token");

    let deps = ok(&router(&[
        "query",
        "deps",
        path,
        "file:cmdrepo:src/web/handler.py",
    ]));
    assert!(deps.lines().all(|line| line.starts_with("- ")), "{deps}");
    let impact = ok(&router(&["query", "impact", path, "load_token"]));
    assert!(
        impact.lines().all(|line| line.starts_with("- ")),
        "{impact}"
    );

    let help = ok(&router(&["query", "--help"]));
    for line in [
        "query symbol <repo_path>",
        "query deps <repo_path>",
        "query impact <repo_path>",
    ] {
        assert!(help.contains(line), "{line:?} in {help}");
    }
    fails(&router(&["query"]), 2, "missing query subcommand");
    fails(
        &router(&["query", "bogus"]),
        2,
        "unsupported query subcommand: bogus",
    );
    for command in ["symbol", "deps", "impact"] {
        let usage = format!("usage: aethyme query {command}");
        fails(&router(&["query", command]), 1, &usage);
        fails(&router(&["query", command, path]), 1, &usage);
    }
    fails(
        &router(&["query", "symbol", "/nonexistent-aethyme", "x"]),
        1,
        "repository path is not a directory",
    );
}

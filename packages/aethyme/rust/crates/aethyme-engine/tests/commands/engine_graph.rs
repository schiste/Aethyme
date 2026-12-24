//! Engine CLI commands that answer from the graph store.

use super::fixture::*;

const TOKEN_ID: &str = "file:cmdrepo:src/auth/token.py";
const HANDLER_ID: &str = "file:cmdrepo:src/web/handler.py";

#[test]
fn node_relation_and_search_commands_answer_from_the_store() {
    let repo = indexed();
    let path = repo.path();
    let run =
        |command: &str, flag: &str, value: &str| engine(&[command, "--repo", path, flag, value]);

    let hits = json(&run("symbol", "--query", "load_token"));
    assert!(
        hits.as_array()
            .unwrap()
            .iter()
            .any(|hit| hit["name"] == "load_token" && hit["file"] == "src/auth/token.py"),
        "{hits}"
    );
    let batch = json(&engine(&[
        "symbol-batch",
        "--repo",
        path,
        "--query",
        "load_token",
        "--query",
        "handle_request",
        "--limit",
        "1",
    ]));
    assert_eq!(batch["load_token"].as_array().unwrap().len(), 1, "{batch}");
    assert_eq!(
        batch["handle_request"][0]["name"], "handle_request",
        "{batch}"
    );

    let node = json(&run("graph-node", "--target", "src/auth/token.py"));
    assert_eq!(node["kind"], "file", "{node}");
    assert_eq!(node["path"], "src/auth/token.py", "{node}");
    for command in [
        "graph-children",
        "graph-parents",
        "graph-callers",
        "graph-callees",
    ] {
        let view = json(&run(command, "--target", "load_token"));
        assert!(view["items"].is_array(), "{command}: {view}");
    }
    let callers = json(&run("graph-callers", "--target", "load_token"));
    assert!(callers.to_string().contains("handle_request"), "{callers}");
    for command in ["graph-docs", "graph-configs"] {
        let view = json(&run(command, "--target", "src/auth/token.py"));
        assert!(view["items"].is_array(), "{command}: {view}");
    }
    let expand = json(&run("graph-expand", "--target", "src/auth/token.py"));
    assert_eq!(expand["target"]["path"], "src/auth/token.py", "{expand}");
    assert!(
        expand["children"].to_string().contains("load_token"),
        "{expand}"
    );
    let impact = json(&run("impact", "--target", "load_token"));
    assert!(impact.is_array(), "{impact}");

    for command in ["graph-node", "graph-expand"] {
        fails(
            &run(command, "--target", "no_such_node"),
            1,
            "node not found: no_such_node",
        );
    }
    fails(
        &engine(&["graph-node", "--repo", path]),
        1,
        "missing required option: --target",
    );
    fails(
        &engine(&["symbol-batch", "--repo", path]),
        1,
        "missing required option: --query",
    );
}

#[test]
fn overview_neighbor_and_activation_commands_answer_from_the_store() {
    let repo = indexed();
    let path = repo.path();

    let overview = json(&engine(&["graph-overview", "--repo", path]));
    assert_eq!(overview["repo"], "cmdrepo", "{overview}");
    let areas = json(&engine(&["query-areas", "--repo", path, "--depth", "1"]));
    let prefixes: Vec<&str> = areas
        .as_array()
        .unwrap()
        .iter()
        .map(|area| area["path_prefix"].as_str().unwrap())
        .collect();
    assert_eq!(prefixes, ["docs", "src"]);
    let native = json(&engine(&["query-overview", "--repo", path]));
    assert!(native["areas"].to_string().contains("src"), "{native}");
    assert!(native["risks"].is_array(), "{native}");

    for (command, id) in [("deps", HANDLER_ID), ("importers", TOKEN_ID)] {
        let lines = ok(&engine(&[command, "--repo", path, "--file", id]));
        assert!(
            lines.lines().all(|line| repo.root.join(line).is_file()),
            "{command} prints repository paths: {lines}"
        );
    }

    let callers = ok(&engine(&[
        "callers",
        "--repo",
        path,
        "--symbol",
        "load_token",
    ]));
    assert!(
        callers.contains("src/web/handler.py:4:    return load_token()"),
        "{callers}"
    );
    assert!(
        !callers.lines().any(|line| line.starts_with(path)),
        "paths are repository-relative: {callers}"
    );
    assert_eq!(
        ok(&engine(&[
            "callers",
            "--repo",
            path,
            "--symbol",
            "zz_absent_zz"
        ])),
        ""
    );

    let map = json(&engine(&[
        "activate",
        "--repo",
        path,
        "--task",
        "Update load_token",
    ]));
    assert!(map["seed_count"].as_u64().unwrap() > 0, "{map}");
    let explain = json(&engine(&[
        "activate",
        "--repo",
        path,
        "--task",
        "Explain this repo",
    ]));
    assert!(explain["activations"].is_array(), "{explain}");
    let seeded = json(&engine(&[
        "activate-from",
        "--repo",
        path,
        "--seed",
        TOKEN_ID,
        "--hops",
        "0",
    ]));
    assert_eq!(seeded["max_depth_reached"], 0, "{seeded}");
}

#[test]
fn task_and_context_commands_answer_from_the_store() {
    let repo = indexed();
    let path = repo.path();
    let task = "Update load_token flow";
    let run = |command: &str| engine(&[command, "--repo", path, "--task", task]);

    let anchors = json(&run("task-anchors"));
    assert_eq!(anchors["task"], task);
    assert!(
        anchors["anchors"].to_string().contains("load_token"),
        "{anchors}"
    );
    let scope = json(&run("task-scope"));
    assert!(
        strings(&scope["in_scope_files"]).contains(&"src/auth/token.py"),
        "{scope}"
    );
    let next = json(&run("task-next"));
    assert!(next["items"].is_array(), "{next}");
    let localized = run("task-localize");
    let localized = json(&localized);
    assert_eq!(localized["anchors"], anchors);
    assert_eq!(localized["scope"], scope);
    assert_eq!(localized["next"], next);
    let profiled = engine(&["task-localize", "--repo", path, "--task", task, "--profile"]);
    assert_eq!(
        json(&profiled),
        localized,
        "profiling does not change the answer"
    );
    let timing = stderr(&profiled);
    for stage in ["redb_open=", "anchors=", "scope=", "next=", "total="] {
        assert!(timing.contains(stage), "{stage} in {timing}");
    }
    let expanded = json(&engine(&[
        "task-expand",
        "--repo",
        path,
        "--target",
        "load_token",
    ]));
    assert_eq!(expanded["node"], "load_token", "{expanded}");

    for command in ["pack", "task-pack", "context", "task-context"] {
        let pack = json(&run(command));
        assert_eq!(pack["task"]["raw"], task, "{command}: {pack}");
    }
    let bounded = json(&engine(&[
        "context",
        "--repo",
        path,
        "--task",
        task,
        "--content-budget",
        "1",
    ]));
    assert_eq!(bounded["budget"]["content_budget"], 1, "{bounded}");

    for command in ["explain", "task-explain"] {
        let text = ok(&engine(&[command, "--repo", path]));
        assert!(text.starts_with("Task: Explain this repo\n"), "{text}");
        for line in [
            "Languages: markdown, python, toml",
            "README: README.md",
            "\nNavigation order:\n- ",
        ] {
            assert!(text.contains(line), "{line:?} in {text}");
        }
    }

    let boundary = json(&engine(&[
        "analyze-usage-boundary",
        "--repo",
        path,
        "--scope",
        "src/auth",
        "--include-methods",
        "--roots",
        "src, ,docs",
        "--budget-ms",
        "60000",
        "--max-evidence-per-symbol",
        "1",
    ]));
    assert_eq!(boundary["query"]["scope"], "src/auth", "{boundary}");
    // The blank root is dropped.
    assert_eq!(
        boundary["query"]["searched_roots"],
        serde_json::json!(["src", "docs"])
    );
    assert!(
        boundary["observability"]["degraded_reasons"]
            .to_string()
            .contains("language_support_limited_to_php"),
        "{boundary}"
    );
}

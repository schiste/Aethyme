//! Native `aethyme graph` front end (python-retirement Phase 1).
//!
//! Replaces the delegated Click group `graph node|children|parents|
//! callers|callees|docs|configs|expand|overview`. Each subcommand reads
//! the redb store, produces the same engine JSON the Python wrapper
//! consumed, and renders it with the exact Click renderer logic:
//!
//! - `--json-output`: Python did `json.dumps(engine_json, indent=2)`,
//!   which preserves the engine's field emission order. serde_json's
//!   default map sorts keys, so re-emitting through `Value` would
//!   reorder — instead [`pretty_json`] re-indents the engine's compact
//!   string textually, preserving order by construction.
//! - text mode: field lookups go through `serde_json::Value` (order-
//!   independent); the one order-sensitive iteration (overview
//!   `signals`) takes its key order from the raw JSON via
//!   [`object_key_order`].
//!
//! Golden-verified byte parity against the Python renderers.

use std::path::PathBuf;

use serde_json::Value;

use crate::cli_args::{self, FlagSpec};
use crate::cli_error::CliError;
use crate::graph::navigation::{
    GraphRelationView, callees_view_redb, callers_view_redb, children_view_redb, configs_view_redb,
    docs_view_redb, graph_expand_view_redb, graph_overview_view_redb, node_view_redb,
    parents_view_redb,
};
use crate::store::redb::graph_store::{GraphStore, GraphStoreError, ReadOnlyGraphStore};

mod completeness;
mod json_format;
mod render_json;
mod render_views;
mod usage;
use completeness::{capitalize, title_case};
pub(crate) use completeness::{emit_completeness_signals, render_number};
pub(crate) use json_format::object_key_order;
pub use json_format::pretty_json;
use render_json::{opt_str, render_subcommand_json};
pub(crate) use render_views::render_relation;
use render_views::{render_expand, render_node, render_overview};
use usage::{graph_help, require_target, usage_line};

/// Navigation subcommands handled here. The lifecycle subcommands
/// (`status`, `units`, `materialize`, `refresh`, `impact`) are routed
/// by the CLI before this function is reached; they are named in the
/// usage message so a caller that mistypes one is told what exists
/// rather than being sent to rebuild a graph store it did not need.
const NAVIGATION_SUBCOMMANDS: &[&str] = &[
    "node", "children", "parents", "callers", "callees", "docs", "configs", "expand", "overview",
];

/// Subcommands that require a `<target>` positional. The previous code
/// printed one usage line for all nine, which was wrong for eight of
/// them: only `overview` takes no target.
const TARGET_SUBCOMMANDS: &[&str] = &[
    "node", "children", "parents", "callers", "callees", "docs", "configs", "expand",
];

/// Run `graph <subcommand> ...`. `args` excludes the leading `graph`.
pub fn run(args: &[String]) -> Result<(), CliError> {
    // `--help` must succeed on every subcommand, so it is handled here
    // rather than by the strict flag parser below. Without this,
    // `aethyme graph node --help` is an unknown-flag usage error and the
    // help contract breaks.
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{}", graph_help());
        return Ok(());
    }

    let Some(subcommand) = args.first() else {
        return Err(CliError::usage(format!(
            "missing graph subcommand\nnavigation: {}\nlifecycle: status | units | materialize | refresh | impact",
            NAVIGATION_SUBCOMMANDS.join(" | ")
        )));
    };
    // Validate the subcommand before touching the filesystem. Opening
    // the store first meant a typo such as `graph nodez` reported a
    // missing graph store, sending the caller to build one it did not
    // need.
    if !NAVIGATION_SUBCOMMANDS.contains(&subcommand.as_str()) {
        return Err(CliError::usage(format!(
            "unsupported graph subcommand: {subcommand}\nnavigation: {}\nlifecycle: status | units | materialize | refresh | impact",
            NAVIGATION_SUBCOMMANDS.join(" | ")
        )));
    }

    let rest = &args[1..];
    let mut specs = cli_args::json_specs().to_vec();
    specs.push(FlagSpec::value("--repo"));
    let parsed = cli_args::parse(&format!("aethyme graph {subcommand}"), rest, &specs)?;
    let json_output = parsed.wants_json();

    // `--repo` is accepted as an alternative to the positional. The
    // positional wins when both are present, preserving the
    // pre-existing `<repo_path> <target>` form.
    let repo_raw = match parsed.positional(0) {
        Some(raw) => raw.clone(),
        None => parsed
            .option("--repo")
            .map(str::to_string)
            .ok_or_else(|| CliError::usage(usage_line(subcommand)))?,
    };
    let repo = {
        let path = PathBuf::from(&repo_raw);
        if !path.is_dir() {
            return Err(CliError::runtime(format!(
                "repository path is not a directory: {repo_raw}"
            )));
        }
        path.canonicalize()
            .map_err(|e| CliError::runtime(e.to_string()))?
    };
    // With `--repo` the target becomes the first positional; with the
    // repo given positionally it is the second.
    let target_index = usize::from(parsed.positional(0).is_some());
    if TARGET_SUBCOMMANDS.contains(&subcommand.as_str()) {
        parsed.expect_max_positionals(&format!("aethyme graph {subcommand}"), target_index + 1)?;
    }
    let store = GraphStore::open_read_only(&repo).map_err(|e| CliError::runtime(e.to_string()))?;

    let target_arg: Option<&str> = if TARGET_SUBCOMMANDS.contains(&subcommand.as_str()) {
        Some(
            parsed
                .positional(target_index)
                .ok_or_else(|| CliError::usage(usage_line(subcommand)))?
                .as_str(),
        )
    } else {
        None
    };

    let raw_json = render_subcommand_json(&store, subcommand, target_arg)?;

    if json_output {
        println!("{}", pretty_json(&raw_json));
        return Ok(());
    }

    let payload: Value =
        serde_json::from_str(&raw_json).map_err(|e| CliError::runtime(e.to_string()))?;
    let rendered = match subcommand.as_str() {
        "node" => render_node(&payload),
        "expand" => render_expand(&payload),
        "overview" => render_overview(&payload, &raw_json),
        _ => render_relation(&payload),
    };
    print!("{rendered}");
    Ok(())
}

/// Regression: the strict flag parser rejects unknown flags, so
/// `aethyme graph node --help` became an unknown-flag usage error unless
/// help is short-circuited first. `help_everywhere` covers this across
/// every command, but it is slow enough that a regression here can slip
/// through review; this pins the graph front end specifically.
#[cfg(test)]
mod help_flag_tests {
    use super::run;

    fn help_exits_zero(args: &[&str]) {
        let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        assert!(
            run(&owned).is_ok(),
            "`aethyme graph {} --help` must succeed",
            owned.join(" ")
        );
    }

    #[test]
    fn every_navigation_subcommand_accepts_help() {
        for subcommand in super::NAVIGATION_SUBCOMMANDS {
            help_exits_zero(&[subcommand, "--help"]);
            help_exits_zero(&[subcommand, "-h"]);
        }
    }

    #[test]
    fn help_wins_over_a_missing_target() {
        // `graph node` without a target is a usage error; with `--help`
        // it must print help instead.
        help_exits_zero(&["node", "--help"]);
    }
}

#[cfg(test)]
mod tests {
    use super::{object_key_order, pretty_json};

    #[test]
    fn pretty_json_matches_python_indent2_shapes() {
        assert_eq!(pretty_json("{}"), "{}");
        assert_eq!(pretty_json("[]"), "[]");
        assert_eq!(
            pretty_json(r#"{"a":1,"b":[1,2],"c":{"d":"x, y"}}"#),
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": {\n    \"d\": \"x, y\"\n  }\n}"
        );
        // Braces/colons inside strings must not trigger structure.
        assert_eq!(
            pretty_json(r#"{"k":"a{b}:c\",d"}"#),
            "{\n  \"k\": \"a{b}:c\\\",d\"\n}"
        );
    }

    #[test]
    fn node_render_surfaces_completeness_signals() {
        // Ported from tests/local/test_cli_completeness_signals.py::
        // test_graph_node_non_json_surfaces_completeness_signals when the
        // graph group went native (Phase 1). Same synthetic payload, same
        // expected lines.
        let payload: serde_json::Value = serde_json::from_str(
            r#"{"id":"fn:demo:main","kind":"function","label":"main",
                "confidence":920,"truncated":true,
                "reason":"result cap reached","caps":{"max_items":50}}"#,
        )
        .unwrap();
        let rendered = super::render_node(&payload);
        assert!(rendered.contains("Confidence: 920"), "{rendered}");
        assert!(rendered.contains("Truncated: yes"), "{rendered}");
        assert!(
            rendered.contains("Truncation reason: result cap reached"),
            "{rendered}"
        );
        assert!(rendered.contains("Caps: {\"max_items\": 50}"), "{rendered}");
    }

    #[test]
    fn pretty_json_preserves_multibyte_utf8() {
        // Caught by the unicode fixture file (Départ.php): the original
        // byte-cast tokenizer emitted mojibake for non-ASCII content.
        assert_eq!(
            pretty_json(r#"{"path":"legacy/Départ.php"}"#),
            "{\n  \"path\": \"legacy/Départ.php\"\n}"
        );
    }

    #[test]
    fn key_order_is_emission_order() {
        let raw = r#"{"repo":"r","signals":{"boundary_clarity":{"score":1},"entrypoint_clarity":{"score":2},"config_hygiene":{"score":3}}}"#;
        assert_eq!(
            object_key_order(raw, "signals"),
            vec!["boundary_clarity", "entrypoint_clarity", "config_hygiene"]
        );
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn a_node_prints_only_the_fields_it_has() {
        let full = serde_json::json!({
            "id": "i", "kind": "file", "label": "l", "confidence": 0.5,
            "path": "p", "area": "a", "language": "rust", "annotations": ["hot"],
        });
        assert_eq!(
            lines(&super::render_node(&full)),
            [
                "ID: i",
                "Kind: file",
                "Label: l",
                "Confidence: 0.5",
                "Path: p",
                "Area: a",
                "Language: rust",
                "Annotations:",
                "- hot",
                "Confidence: 0.5",
            ]
        );
        let bare = serde_json::json!({"confidence": null, "annotations": [], "path": null});
        assert_eq!(
            lines(&super::render_node(&bare)),
            ["ID: ", "Kind: ", "Label: "]
        );
    }

    #[test]
    fn expansions_and_overviews_skip_empty_sections() {
        let item = serde_json::json!(
            {"display": "d", "kind": "function", "relation": "calls", "confidence": 850}
        );
        let expand = serde_json::json!({
            "target": {"label": "t", "kind": "file", "path": "p"},
            "parents": [], "callers": [item], "risks": ["auth"],
        });
        assert_eq!(
            lines(&super::render_expand(&expand)),
            [
                "Target: t (file)",
                "Path: p",
                "Callers:",
                "- d (function, calls, conf=850)",
                "Risks:",
                "- auth",
            ]
        );

        let raw = r#"{"repo":"r","signals":{"z_last":{"score":1,"level":"weak"},
            "a_first":{"score":2,"level":"strong"}},"code_areas":["src"],
            "subareas":[],"representative_code_files":["m.rs"]}"#;
        let payload = serde_json::from_str(raw).unwrap();
        assert_eq!(
            lines(&super::render_overview(&payload, raw)),
            [
                "Repository: r",
                "Signals:",
                "- z last: 1 (weak)",
                "- a first: 2 (strong)",
                "Code Areas:",
                "- src",
                "Representative Code Files:",
                "- m.rs",
            ]
        );
    }

    #[test]
    fn completeness_says_when_a_result_was_cut_and_how_sure_it_is() {
        let render = |payload: serde_json::Value| {
            let mut out = String::new();
            super::emit_completeness_signals(&payload, &mut out);
            out
        };
        assert_eq!(
            render(serde_json::json!({"truncated": false, "reason": "ignored"})),
            "Truncated: no\n"
        );
        assert_eq!(
            render(serde_json::json!({
                "truncated": true, "reason": "cap",
                "confidence": {"anchor_confidence": 0.9, "scope_confidence": null},
                "caps": {"a": 1, "b": 2.5},
            })),
            "Truncated: yes\nTruncation reason: cap\nConfidence: anchor=0.9, scope=n/a\n\
             Caps: {\"a\": 1, \"b\": 2.5}\n"
        );
        assert_eq!(
            render(serde_json::json!({"confidence": {}, "caps": {}})),
            ""
        );
        assert_eq!(super::render_number(&serde_json::json!("x")), "\"x\"");
        assert_eq!(super::capitalize(""), "");
    }

    #[test]
    fn the_library_front_end_answers_help_and_names_a_missing_subcommand() {
        let run = |args: &[&str]| {
            let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            super::run(&owned)
        };
        for flag in ["--help", "-h"] {
            assert!(run(&[flag]).is_ok(), "{flag}");
        }
        let missing = run(&[]).unwrap_err();
        assert_eq!(missing.exit_code(), 2);
        assert!(missing.message().starts_with("missing graph subcommand"));
    }
}

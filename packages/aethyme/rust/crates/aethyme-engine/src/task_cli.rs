//! Native `aethyme task` front end (python-retirement Phase 1).
//!
//! Replaces the delegated Click group `task pack|context|anchors|scope|
//! next|expand|explain`. JSON modes reuse [`crate::graph_cli::pretty_json`]
//! (Python's `json.dumps(indent=2)`) except `context --json-output`,
//! which Python emitted compact-with-spaces (`json.dumps(result)` —
//! `", "` / `": "` separators): [`compact_json_python_style`] replicates
//! that. `next` shares the relation renderer with the graph group;
//! `explain` renders from the redb-built context pack so task flows do not
//! rebuild an in-memory `RepositoryMap`.
//!
//! Golden-verified byte parity against the Python renderers.

use crate::cli_error::CliError;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::graph::navigation::{
    task_anchors_view_redb, task_expand_view_redb, task_next_view_redb, task_scope_view_redb,
};
use crate::graph_cli::{emit_completeness_signals, pretty_json, render_relation};
use crate::model::task::TaskInput;
use crate::pipeline::{build_context_pack_redb, build_context_pack_with_content_redb};
use crate::store::redb::graph_store::GraphStore;

mod format;
mod pack;
mod scope;
pub use format::compact_json_python_style;
use format::{opt_value, pack_json};
#[cfg(test)]
use pack::render_explain_from_pack;
use pack::{render_explain, render_pack_summary, value_reason_line};
use scope::{render_scope, render_task_expand};

/// Run `task <subcommand> ...`. `args` excludes the leading `task`.
pub fn run(args: &[String]) -> Result<(), CliError> {
    // `--help` must succeed on every subcommand; handle it before the
    // strict flag parser rejects it as an unknown flag.
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("aethyme task — task-scoped context from the graph store");
        for subcommand in [
            "pack", "context", "anchors", "scope", "next", "expand", "explain",
        ] {
            println!(
                "  aethyme task {subcommand} --repo <path> [--task <text>] [--json|--json-output]"
            );
        }
        return Ok(());
    }
    let Some(subcommand) = args.first() else {
        return Err(CliError::usage(
            "missing task subcommand (pack | context | anchors | scope | next | expand | explain)",
        ));
    };
    let rest = &args[1..];
    let json_output = rest.iter().any(|a| a == "--json-output");

    let repo = {
        let raw = opt_value(rest, "--repo")
            .ok_or_else(|| format!("usage: aethyme task {subcommand} --repo <path> ..."))?;
        let path = PathBuf::from(&raw);
        if !path.is_dir() {
            return Err(CliError::runtime(format!(
                "repository path is not a directory: {raw}"
            )));
        }
        path.canonicalize().map_err(|e| e.to_string())?
    };

    let task_text = || {
        opt_value(rest, "--task")
            .ok_or_else(|| format!("usage: aethyme task {subcommand} --repo <path> --task <text>"))
    };

    match subcommand.as_str() {
        "pack" => {
            let intent = task_text()?;
            let raw =
                crate::knowledge_service::context::pack(&repo, &intent, pack_json(&repo, &intent)?);
            if json_output {
                println!("{}", pretty_json(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                println!("{}", render_pack_summary(&payload));
                if let Some(view) = payload.get("knowledge_context") {
                    println!("Untrusted public evidence (verify sources) {view}");
                }
            }
        }
        "context" => {
            let content_budget: usize = opt_value(rest, "--content-budget")
                .and_then(|s| s.parse().ok())
                .unwrap_or(80_000);
            let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
            let intent = task_text()?;
            let task = TaskInput::from_task_text(&intent);
            let pack = build_context_pack_with_content_redb(&repo, &store, task, content_budget)
                .map_err(|e| e.to_string())?;
            let mut raw = Vec::new();
            crate::json::write_context_pack(&mut raw, &pack).map_err(|e| e.to_string())?;
            let raw = String::from_utf8(raw).map_err(|e| e.to_string())?;
            let raw = crate::knowledge_service::context::pack(&repo, &intent, raw);
            if json_output {
                println!("{}", compact_json_python_style(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                println!("{}", render_pack_summary(&payload));
                if let Some(view) = payload.get("knowledge_context") {
                    println!("Untrusted public evidence (verify sources) {view}");
                }
            }
        }
        "anchors" => {
            let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
            let task = TaskInput::from_task_text(&task_text()?);
            let raw = crate::json::task_anchors_view(
                &task_anchors_view_redb(&store, &task).map_err(|e| e.to_string())?,
            );
            if json_output {
                println!("{}", pretty_json(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                let mut out = String::new();
                out.push_str(&format!(
                    "Task: {}\n",
                    payload["task"].as_str().unwrap_or_default()
                ));
                if let Some(anchors) = payload.get("anchors").and_then(Value::as_array) {
                    for anchor in anchors {
                        out.push_str(&format!(
                            "- {} ({}): {}\n",
                            anchor["id"].as_str().unwrap_or_default(),
                            anchor["kind"].as_str().unwrap_or_default(),
                            anchor["reason"].as_str().unwrap_or_default(),
                        ));
                    }
                }
                print!("{out}");
            }
        }
        "scope" => {
            let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
            let task = TaskInput::from_task_text(&task_text()?);
            let raw = crate::json::task_scope_view(
                &task_scope_view_redb(&store, &task).map_err(|e| e.to_string())?,
            );
            if json_output {
                println!("{}", pretty_json(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                print!("{}", render_scope(&payload));
            }
        }
        "next" => {
            let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
            let task = TaskInput::from_task_text(&task_text()?);
            let raw = crate::json::graph_relation(
                &task_next_view_redb(&store, &task).map_err(|e| e.to_string())?,
            );
            if json_output {
                println!("{}", pretty_json(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                print!("{}", render_relation(&payload));
            }
        }
        "expand" => {
            let node = opt_value(rest, "--node").ok_or_else(|| {
                "usage: aethyme task expand --repo <path> --node <target>".to_string()
            })?;
            let store = GraphStore::open_read_only(&repo).map_err(|e| e.to_string())?;
            let raw = crate::json::task_expand_view(
                &task_expand_view_redb(&store, &node).map_err(|e| e.to_string())?,
            );
            if json_output {
                println!("{}", pretty_json(&raw));
            } else {
                let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                print!("{}", render_task_expand(&payload));
            }
        }
        "explain" => {
            let task_value =
                opt_value(rest, "--task").unwrap_or_else(|| "Explain this repo".to_string());
            println!("{}", render_explain(&repo, &task_value)?);
        }
        other => {
            return Err(CliError::usage(format!(
                "unsupported task subcommand: {other}"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::compact_json_python_style;

    #[test]
    fn scope_render_surfaces_reason_fields() {
        // Ported from test_task_scope_non_json_renders_reason_fields when
        // the task group went native (Phase 1).
        let payload: serde_json::Value = serde_json::from_str(
            r#"{"task":"Update auth flow",
                "in_scope_files":[{"value":"src/auth.py","reason":"anchor file"}],
                "in_scope_areas":[{"value":"src","reason":"contains anchor"}],
                "out_of_scope":[{"value":"docs","reason":"non-runtime"}],
                "risks":["auth regression"]}"#,
        )
        .unwrap();
        let rendered = super::render_scope(&payload);
        assert!(
            rendered.contains("- src/auth.py (anchor file)"),
            "{rendered}"
        );
        assert!(rendered.contains("- src (contains anchor)"), "{rendered}");
        assert!(rendered.contains("- docs (non-runtime)"), "{rendered}");
        assert!(rendered.contains("- auth regression"), "{rendered}");
    }

    #[test]
    fn pack_summary_surfaces_confidence_caps_truncation() {
        // Ported from test_render_pack_summary_includes_confidence_caps_
        // and_truncation (rendering/context_pack.py deleted in Phase 1).
        let payload: serde_json::Value = serde_json::from_str(
            r#"{"task":{"raw":"Explain this repo"},
                "confidence":{"anchor_confidence":0.91,"scope_confidence":0.73},
                "budget":{"max_anchors":3,"max_files":5},
                "file_contents":[{"path":"src/big.py","end_line":120,"total_lines":300}]}"#,
        )
        .unwrap();
        let rendered = super::render_pack_summary(&payload);
        assert!(
            rendered.contains("Confidence: anchor=0.91, scope=0.73"),
            "{rendered}"
        );
        assert!(
            rendered.contains("Caps: max_anchors=3, max_files=5"),
            "{rendered}"
        );
        assert!(
            rendered.contains("- src/big.py (120/300 lines)"),
            "{rendered}"
        );
    }

    #[test]
    fn explain_renderer_uses_context_pack_summary() {
        let payload: serde_json::Value = serde_json::from_str(
            r#"{"task":{"raw":"Explain this repo"},
                "summary":{
                    "snapshot":{"languages":["rust"],"top_level_dirs":["src"],"readme_path":"README.md"},
                    "files_count":2,
                    "functions_count":3,
                    "classes_count":1,
                    "docs_count":1,
                    "configs_count":1
                },
                "overview":{
                    "overview_docs":["README.md"],
                    "code_areas":["src"],
                    "reference_areas":["docs"],
                    "subareas":["src/graph"],
                    "entrypoints":["src/bin/aethyme.rs"],
                    "key_configs":["Cargo.toml"],
                    "representative_code_files":["src/lib.rs"],
                    "representative_docs":["README.md"]
                },
                "navigation_order":["src/lib.rs"],
                "risk_flags":[],
                "confidence":{"anchor_confidence":0.85,"scope_confidence":0.8},
                "budget":{"max_anchors":5,"max_files":8}}"#,
        )
        .unwrap();
        let rendered = super::render_explain_from_pack(&payload);

        assert!(rendered.contains("Task: Explain this repo"), "{rendered}");
        assert!(rendered.contains("Languages: rust"), "{rendered}");
        assert!(
            rendered.contains("Top-level directories: src"),
            "{rendered}"
        );
        assert!(rendered.contains("Files indexed: 2"), "{rendered}");
        assert!(rendered.contains("Functions indexed: 3"), "{rendered}");
        assert!(rendered.contains("README: README.md"), "{rendered}");
        assert!(rendered.contains("- src/lib.rs"), "{rendered}");
    }

    #[test]
    fn python_compact_separators() {
        assert_eq!(
            compact_json_python_style(r#"{"a":1,"b":["x,y","z:w"],"c":{}}"#),
            r#"{"a": 1, "b": ["x,y", "z:w"], "c": {}}"#
        );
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
        assert!(missing.message().starts_with("missing task subcommand"));
    }
}

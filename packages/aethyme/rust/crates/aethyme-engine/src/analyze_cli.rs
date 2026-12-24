//! Native `aethyme analyze dead-code` (the final Phase 1 flip).
//!
//! Mirrors the engine's `analyze-dead-code` arm in-process and ports
//! the Click command's three formats: `summary` (text), `full-json`
//! (answer + `command_observability`), and `eval-json` (the
//! task-ready `unused_functions` shape from `_dead_code_eval_json`).
//!
//! Ordered emission: Python emitted dicts in insertion order; serde
//! maps sort keys, so composed objects are built textually and
//! pretty-printed with [`crate::graph_cli::pretty_json`]. The
//! `output_size_bytes` fixed-point loop is ported as-is.
//!
//! Sanctioned reinterpretation (recorded in cli-surface-v1.md): the
//! observability `index_freshness` and `engine` blocks are now
//! store/binary-backed — the Python originals reported transport-era
//! cache keys and shelled `git status` for dirty state, output the
//! CTO wrapper corrupts in Chau7 tabs (chau7#77).

use crate::cli_error::CliError;
use std::path::PathBuf;

use serde_json::Value;

use crate::graph::analyzers::analyze_dead_code;
use crate::graph_cli::pretty_json;
use crate::map::RepositoryMap;

mod options;
mod output_size;
mod report;
use options::{jstr, opt};
#[cfg(test)]
use output_size::replace_output_size;
use output_size::{fixed_point_output_size, fixed_point_pretty, inject_answer_size_slot};
use report::{eval_item_json, observability_json};

/// Run `analyze <subcommand> ...`. `args` excludes the leading `analyze`.
pub fn run(args: &[String]) -> Result<(), CliError> {
    // `--help` must succeed on every subcommand; handle it before the
    // strict flag parser rejects it as an unknown flag.
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("aethyme analyze — static analysis over the graph");
        println!(
            "  aethyme analyze dead-code --repo <path> [--scope <prefix>] [--format summary|full-json|eval-json] [--json|--json-output]"
        );
        return Ok(());
    }
    let Some(subcommand) = args.first() else {
        return Err(CliError::usage(
            "missing analyze subcommand (dead-code)".to_string(),
        ));
    };
    if subcommand != "dead-code" {
        return Err(CliError::usage(format!(
            "unsupported analyze subcommand: {subcommand}"
        )));
    }
    let rest = &args[1..];

    let repo = {
        let raw = opt(rest, "--repo").ok_or_else(|| {
            "usage: aethyme analyze dead-code --repo <path> --scope <prefix>".to_string()
        })?;
        let path = PathBuf::from(&raw);
        if !path.is_dir() {
            return Err(CliError::runtime(format!(
                "repository path is not a directory: {raw}"
            )));
        }
        path.canonicalize().map_err(|e| e.to_string())?
    };
    let scope = opt(rest, "--scope").ok_or_else(|| {
        "usage: aethyme analyze dead-code --repo <path> --scope <prefix>".to_string()
    })?;
    let boundary = opt(rest, "--boundary").unwrap_or_else(|| "outside-directory".to_string());
    if boundary != "outside-directory" {
        return Err(CliError::usage(format!(
            "unsupported --boundary: {boundary}"
        )));
    }
    let roots: Vec<String> = opt(rest, "--roots")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let include_methods = rest.iter().any(|a| a == "--include-methods");
    let show_observability = rest.iter().any(|a| a == "--show-observability");
    let json_output = rest.iter().any(|a| a == "--json-output");
    let mut format = opt(rest, "--format").unwrap_or_else(|| "summary".to_string());
    if json_output && format == "summary" {
        format = "full-json".to_string();
    }

    let map = RepositoryMap::build_with_fragment_preference(&repo, false, |_| {})?.0;

    let answer = analyze_dead_code(&map, &scope, &roots, include_methods);
    let raw = serde_json::to_string(&answer).map_err(|e| e.to_string())?;
    let payload: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;

    match format.as_str() {
        "full-json" => {
            let observability = observability_json(
                &repo,
                &scope,
                &roots,
                &boundary,
                include_methods,
                "full-json",
                &payload,
            );
            // Python appended command_observability to the answer dict,
            // and its size loop also stamped output_size_bytes into the
            // answer's own observability block (dict assignment appends
            // the key last).
            let with_slot = inject_answer_size_slot(&raw);
            let body = with_slot
                .strip_suffix('}')
                .ok_or_else(|| "answer JSON malformed".to_string())?
                .to_string();
            let template = format!("{body},\"command_observability\":{observability}}}");
            // Python order: command_observability loop first (its marker is
            // the LAST occurrence), then the answer observability (FIRST).
            let after_first = fixed_point_output_size(&template, Occurrence::Last);
            println!("{}", fixed_point_pretty(&after_first, Occurrence::First));
        }
        "eval-json" => {
            let mut parts: Vec<String> = Vec::new();
            let items = |key: &str, statuses: Option<&[&str]>| -> String {
                let list = payload
                    .get(key)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let rendered: Vec<String> = list
                    .iter()
                    .filter(|c| match statuses {
                        Some(allowed) => c
                            .get("status")
                            .and_then(Value::as_str)
                            .map(|s| allowed.contains(&s))
                            .unwrap_or(false),
                        None => true,
                    })
                    .map(eval_item_json)
                    .collect();
                format!("[{}]", rendered.join(","))
            };
            parts.push(format!(
                "\"unused_functions\":{}",
                items("candidates", Some(&["Unused", "Ambiguous"]))
            ));
            parts.push(format!(
                "\"excluded_functions\":{}",
                items("excluded", None)
            ));
            if show_observability {
                parts.push(format!(
                    "\"observability\":{}",
                    observability_json(
                        &repo,
                        &scope,
                        &roots,
                        &boundary,
                        include_methods,
                        "eval-json",
                        &payload
                    )
                ));
            }
            let template = format!("{{{}}}", parts.join(","));
            println!("{}", fixed_point_output_size(&template, Occurrence::Last));
        }
        "summary" => {
            println!(
                "Analyzer: {} v{}",
                payload["analyzer"].as_str().unwrap_or_default(),
                payload["version"].as_str().unwrap_or_default(),
            );
            println!(
                "Scope: {}",
                payload["query"]["scope"].as_str().unwrap_or_default()
            );
            let s = &payload["summary"];
            println!(
                "Candidates: {} total, {} unused, {} ambiguous, {} used",
                s["total_candidates"], s["unused"], s["ambiguous"], s["used"]
            );
            println!("Candidates:");
            if let Some(candidates) = payload.get("candidates").and_then(Value::as_array) {
                for c in candidates {
                    println!(
                        "- {}::{} [{}] conf={:.2}",
                        c["function"]["defined_in"].as_str().unwrap_or_default(),
                        c["function"]["name"].as_str().unwrap_or_default(),
                        c["status"].as_str().unwrap_or_default(),
                        c["confidence"].as_f64().unwrap_or(0.0),
                    );
                }
            }
        }
        other => return Err(CliError::usage(format!("unsupported --format: {other}"))),
    }
    Ok(())
}

/// Port of `_echo_json_with_output_size` / `_set_output_size`: up to 5
/// iterations of "measure rendered bytes; stop if the stored value
/// already equals the measurement, else store it and re-render" —
/// including Python's quirk that the final value can lag the final
/// text length when digit counts shift.
#[derive(Clone, Copy)]
enum Occurrence {
    First,
    Last,
}

#[cfg(test)]
mod tests {
    use super::{Occurrence, fixed_point_output_size, replace_output_size};

    #[test]
    fn output_size_converges_like_python() {
        let compact = r#"{"a":1,"observability":{"output_size_bytes":null}}"#;
        let rendered = fixed_point_output_size(compact, Occurrence::Last);
        let reported: usize = rendered
            .split("\"output_size_bytes\": ")
            .nth(1)
            .unwrap()
            .trim_end_matches(['\n', '}', ' '])
            .parse()
            .unwrap();
        // Python semantics: value equals the length of SOME prior render;
        // within ±2 of the final length when digit counts are stable.
        assert!(reported.abs_diff(rendered.len()) <= 2, "{rendered}");
    }

    #[test]
    fn replace_reports_existing_numeric_value() {
        let (existing, updated) =
            replace_output_size("\"output_size_bytes\": 42}", 50, Occurrence::Last);
        assert_eq!(existing, Some(42));
        assert!(updated.contains(": 50}"));
    }
}

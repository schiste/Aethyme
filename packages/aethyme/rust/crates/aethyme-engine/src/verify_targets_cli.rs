//! Bounded source verification for `aethyme explore` output.
//!
//! `explore` ranks targets; this module only turns selected target rows into
//! small source spans so agents can verify without broad `rg`/`sed` loops.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

mod anchors;
mod candidates;
mod dedupe;
mod input;
mod selection;
mod span_checks;
mod spans;
mod terms;
mod verify;
use anchors::{best_anchor_line, push_term, symbol_name_from_declaration};
use candidates::{candidate_from_target_value, candidate_usefulness_score};
use dedupe::{candidate_key, candidate_search_text, dedupe_candidates};
use input::{contains_any, read_input, read_option, read_usize_option};
pub(crate) use selection::verify_top_targets;
use selection::{collect_candidates, select_candidates};
use span_checks::{leading_spaces, matched_terms_in_span, resolve_repo_path};
#[cfg(test)]
use spans::python_span;
use spans::span_for_anchor;
use terms::{request_terms, request_text, verification_terms};
use verify::verify_candidate;

pub enum VerifyTargetsCliOutcome {
    Done,
    BadUsage(String),
    Failed(String),
}

#[derive(Debug, Serialize)]
struct VerifyTargetsReport {
    schema_version: &'static str,
    source: String,
    limits: VerifyTargetsLimits,
    targets: Vec<VerifiedTarget>,
    omitted_targets: usize,
    total_line_count: usize,
    truncated: bool,
}

#[derive(Debug, Serialize)]
struct VerifyTargetsLimits {
    max_targets: usize,
    max_lines: usize,
}

#[derive(Debug, Serialize)]
pub(crate) struct VerifiedTarget {
    pub(crate) rank: usize,
    source: String,
    kind: String,
    target: String,
    pub(crate) path: String,
    pub(crate) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) line_span: Option<LineSpan>,
    pub(crate) matched_terms: Vec<String>,
    pub(crate) lines: Vec<SourceLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct LineSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    line_count: usize,
}

#[derive(Debug, Serialize)]
pub(crate) struct SourceLine {
    pub(crate) line: usize,
    pub(crate) text: String,
}

#[derive(Debug, Clone)]
struct CandidateTarget {
    source: String,
    kind: String,
    target: String,
    path: String,
    reason: String,
    line_refs: Vec<usize>,
}

enum VerifyTargetsError {
    BadUsage(String),
    Failed(String),
}

pub fn run(args: &[String]) -> VerifyTargetsCliOutcome {
    match run_inner(args) {
        Ok(()) => VerifyTargetsCliOutcome::Done,
        Err(VerifyTargetsError::BadUsage(message)) => VerifyTargetsCliOutcome::BadUsage(message),
        Err(VerifyTargetsError::Failed(message)) => VerifyTargetsCliOutcome::Failed(message),
    }
}

fn run_inner(args: &[String]) -> Result<(), VerifyTargetsError> {
    let from = read_option(args, "--from").map_err(VerifyTargetsError::BadUsage)?;
    let repo = read_option(args, "--repo")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let max_targets = read_usize_option(args, "--max-targets", 2)?;
    let max_lines = read_usize_option(args, "--max-lines", 80)?;
    if max_targets == 0 {
        return Err(VerifyTargetsError::BadUsage(
            "verify-targets: --max-targets must be greater than 0".to_string(),
        ));
    }
    if max_lines == 0 {
        return Err(VerifyTargetsError::BadUsage(
            "verify-targets: --max-lines must be greater than 0".to_string(),
        ));
    }

    let repo = repo
        .canonicalize()
        .map_err(|error| VerifyTargetsError::Failed(format!("canonicalize --repo: {error}")))?;
    if !repo.is_dir() {
        return Err(VerifyTargetsError::BadUsage(format!(
            "verify-targets: --repo path is not a directory: {}",
            repo.display()
        )));
    }

    let raw = read_input(&from)?;
    let explore: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| VerifyTargetsError::BadUsage(format!("parse --from JSON: {error}")))?;
    let candidates = dedupe_candidates(collect_candidates(&explore));
    let candidate_count = candidates.len();
    let selected = select_candidates(&explore, candidates, max_targets);

    let mut remaining_lines = max_lines;
    let mut targets = Vec::new();
    for (index, candidate) in selected.iter().enumerate() {
        if remaining_lines == 0 {
            break;
        }
        let verified = verify_candidate(&repo, candidate, index + 1, remaining_lines);
        remaining_lines = remaining_lines.saturating_sub(verified.lines.len());
        targets.push(verified);
    }

    let total_line_count = targets
        .iter()
        .map(|target| target.lines.len())
        .sum::<usize>();
    let omitted_targets = candidate_count.saturating_sub(targets.len());
    let report = VerifyTargetsReport {
        schema_version: "aethyme-verify-targets-v1",
        source: from,
        limits: VerifyTargetsLimits {
            max_targets,
            max_lines,
        },
        targets,
        omitted_targets,
        total_line_count,
        truncated: omitted_targets > 0 || total_line_count >= max_lines,
    };
    let json = serde_json::to_string_pretty(&report)
        .map_err(|error| VerifyTargetsError::Failed(format!("serialize report: {error}")))?;
    println!("{json}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_python_block_from_target_label() {
        let lines = vec![
            "import os".to_string(),
            "".to_string(),
            "@decorator".to_string(),
            "def validate_invoice(raw_invoice):".to_string(),
            "    if not raw_invoice.startswith(\"inv_\"):".to_string(),
            "        raise ValueError()".to_string(),
            "    return raw_invoice".to_string(),
            "".to_string(),
            "def other():".to_string(),
            "    pass".to_string(),
        ];
        let (start, end) = python_span(&lines, 3);
        assert_eq!((start, end), (2, 8));
    }

    #[test]
    fn subsystem_targets_inherit_line_refs_from_the_matching_hint() {
        let explore = serde_json::json!({
            "subsystems": [{"top_verification_targets": [
                {"kind": "source_file", "target": "src/a.rs", "path": "src/a.rs"}
            ]}],
            "navigation_hints": [
                {"kind": "source_file", "target": "src/a.rs", "path": "src/a.rs",
                 "evidence": {"line_refs": [{"line": 42}, {"line": 7}]}}
            ]
        });
        let candidates = dedupe_candidates(collect_candidates(&explore));
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].source.starts_with("subsystems["));
        assert_eq!(candidates[0].line_refs, [42, 7]);
    }

    #[test]
    fn rejects_generated_artifact_paths() {
        let repo = Path::new("/tmp/repo");
        assert!(resolve_repo_path(repo, ".aethyme/graph_store.redb").is_none());
        assert!(resolve_repo_path(repo, "../outside.py").is_none());
    }
}

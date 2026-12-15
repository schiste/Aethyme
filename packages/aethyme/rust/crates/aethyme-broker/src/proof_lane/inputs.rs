//! The Git and graph reads behind `proof plan`: the change, its symbols at
//! the graph's base revision (`changed_symbols`, in process), and each
//! symbol's head-side lines and digest.
//!
//! Units are bound to one revision, so the patch is taken from that
//! revision when it is an ancestor of head (restricted to the files the
//! session changed); otherwise from the session base. Any status but `ok`
//! means freshness cannot be proven: every symbol is skipped as
//! `unavailable_units` and nothing is attempted.

use std::path::Path;

use super::head_range::{head_range, hunks_by_head_path};
use super::plan::{Candidate, SkipReason, Skipped};
use crate::{GraphImpactLookup, GraphImpactProvider, GraphImpactQuery};

/// The symbols of one change, located at head.
#[derive(Debug, Clone, Default)]
pub struct PlanInputs {
    pub base: Option<String>,
    pub head: Option<String>,
    pub units_revision: Option<String>,
    pub status: String,
    pub explanation: String,
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<Skipped>,
}

impl PlanInputs {
    fn unavailable(explanation: String) -> Self {
        Self {
            status: "unavailable".into(),
            skipped: vec![Skipped {
                reason: SkipReason::UnavailableUnits,
                candidate: None,
                detail: Some(explanation.clone()),
            }],
            explanation,
            ..Self::default()
        }
    }
}

/// `changed_symbols` needs no impact traversal; this provider answers
/// "missing" without opening the graph store.
struct SymbolsOnly;

impl GraphImpactProvider for SymbolsOnly {
    fn name(&self) -> &str {
        "proof_lane_symbols_only"
    }

    fn lookup(&self, _query: &GraphImpactQuery<'_>) -> GraphImpactLookup {
        GraphImpactLookup::graph_missing("proof plan reads changed symbols only")
    }
}

fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::git::git_command();
    command.current_dir(root).args(args);
    let output = {
        let _span = crate::phase_telemetry::subprocess_span(&command);
        command.output()
    }
    .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Collect the change between `session_base` (or `base_override`) and
/// `head`, run in `checkout` (any checkout of the repository), against the
/// graph units under `main_root`.
pub fn collect(
    main_root: &Path,
    checkout: &Path,
    session_base: Option<&str>,
    base_override: Option<&str>,
    head: &str,
) -> PlanInputs {
    let repo = match crate::GitRepo::discover(checkout) {
        Ok(repo) => repo,
        Err(error) => {
            return PlanInputs::unavailable(format!("cannot open the repository: {error}"));
        }
    };
    let Some(head) = repo.resolve_ref(head) else {
        return PlanInputs::unavailable(format!("head {head:?} does not resolve"));
    };
    let units_revision = aethyme_graph_storage::read_coverage(main_root)
        .ok()
        .and_then(|coverage| coverage.indexed_revision);
    let Some(change_base) = base_override
        .or(session_base)
        .and_then(|base| repo.resolve_ref(base))
    else {
        return PlanInputs::unavailable("no base revision: pass --base or --session".into());
    };
    let units_base = match (base_override, &units_revision) {
        (None, Some(units)) if repo.is_ancestor(units, &head) => units.clone(),
        _ => change_base.clone(),
    };
    let mut inputs = match changed_symbols(main_root, checkout, &change_base, &units_base, &head) {
        Ok(inputs) => inputs,
        Err(explanation) => PlanInputs::unavailable(explanation),
    };
    if inputs.status == "ok" {
        locate_at_head(&repo, &head, &mut inputs);
    }
    inputs.base = Some(units_base);
    inputs.head = Some(head);
    inputs.units_revision = units_revision;
    inputs
}

fn changed_symbols(
    main_root: &Path,
    checkout: &Path,
    change_base: &str,
    units_base: &str,
    head: &str,
) -> Result<PlanInputs, String> {
    let names = git_text(checkout, &["diff", "--name-only", "-z", change_base, head])?;
    let files: Vec<String> = names
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if files.is_empty() {
        return Ok(PlanInputs {
            status: "ok".into(),
            explanation: "the change touches no files".into(),
            ..PlanInputs::default()
        });
    }
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "-M",
        "-U0",
        units_base,
        head,
        "--",
    ];
    args.extend(files.iter().map(String::as_str));
    let patch_text = git_text(checkout, &args)?;
    let patch = crate::parse_patch(&patch_text).map_err(|error| error.to_string())?;
    let report = {
        let _span = crate::phase_telemetry::span("proof_plan_impact");
        crate::revision_bound_impact_report_for_patch(
            main_root,
            units_base,
            units_base,
            &files,
            Some(&patch),
            crate::GraphImpactMode::Calls,
            crate::GRAPH_IMPACT_RESULT_LIMIT,
            &SymbolsOnly,
        )
        .map_err(|error| error.to_string())?
    };
    let ok = report.changed_symbols_status == crate::GraphImpactChangedSymbolsStatus::Ok;
    let status = serde_json::to_value(report.changed_symbols_status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unavailable".into());
    let hunks = hunks_by_head_path(&patch_text);
    let mut inputs = PlanInputs {
        status,
        explanation: report.changed_symbols_explanation.clone(),
        ..PlanInputs::default()
    };
    for symbol in report.changed_symbols {
        let mut candidate = Candidate {
            node_ref: symbol.node_ref,
            path: symbol.path,
            symbol_identity: symbol.symbol_identity,
            kind: symbol.kind,
            start_line: symbol.start_line,
            end_line: symbol.end_line,
            content_digest: symbol.base_content_digest,
        };
        if !ok {
            inputs.skipped.push(Skipped {
                reason: SkipReason::UnavailableUnits,
                candidate: Some(candidate),
                detail: Some("base-side lines and digest; freshness cannot be proven".into()),
            });
            continue;
        }
        match head_range(
            hunks.get(&candidate.path).map_or(&[][..], Vec::as_slice),
            candidate.start_line,
            candidate.end_line,
        ) {
            Some((start, end)) => {
                (candidate.start_line, candidate.end_line) = (start, end);
                inputs.candidates.push(candidate);
            }
            None => inputs.skipped.push(Skipped {
                reason: SkipReason::RemovedAtHead,
                candidate: Some(candidate),
                detail: None,
            }),
        }
    }
    if !ok && inputs.skipped.is_empty() {
        inputs.skipped.push(Skipped {
            reason: SkipReason::UnavailableUnits,
            candidate: None,
            detail: Some(inputs.explanation.clone()),
        });
    }
    Ok(inputs)
}

/// Replace each candidate's base digest with its head digest, or skip it
/// when its file or lines are gone at head.
fn locate_at_head(repo: &crate::GitRepo, head: &str, inputs: &mut PlanInputs) {
    let mut located = Vec::new();
    for mut candidate in std::mem::take(&mut inputs.candidates) {
        let digest = repo
            .file_at_commit(head, &candidate.path)
            .ok()
            .flatten()
            .and_then(|content| {
                aethyme_graph_indexer::unit_digest::line_range_digest(
                    &content,
                    candidate.start_line,
                    candidate.end_line,
                )
            });
        match digest {
            Some(digest) => {
                candidate.content_digest = digest;
                located.push(candidate);
            }
            None => inputs.skipped.push(Skipped {
                reason: SkipReason::RemovedAtHead,
                candidate: Some(candidate),
                detail: None,
            }),
        }
    }
    inputs.candidates = located;
}

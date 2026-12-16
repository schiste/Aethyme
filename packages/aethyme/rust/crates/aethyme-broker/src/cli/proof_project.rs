//! `aethyme broker advanced proof project <flight|cert> <start|resume|status|list>`.
//! A lane that is not enabled answers from the config alone: no ledger, no
//! workdir, no lock.

use std::path::Path;

use super::proof::print;
use super::*;
use crate::proof_lane::{self, ProjectAction, ProjectLane, ProjectRequest, ProofConfig};

const USAGE: &str = "usage: aethyme broker advanced proof project <flight|cert> \
<start|resume|status|list|repin-semantics> [<name>] [--head <rev>] [--detach] [--json]";

fn render_list(report: &proof_lane::ProjectListReport) -> String {
    if !report.enabled {
        return format!(
            "Proof {} lane is disabled ([proof.{}] enabled = false).",
            report.lane.as_str(),
            report.lane.as_str()
        );
    }
    let mut text = format!(
        "Proof {} lane: {} session(s) today, {} tokens today, {} this week.",
        report.lane.as_str(),
        report.usage.sessions_today,
        report.usage.tokens_today,
        report.usage.tokens_week
    );
    if let Some(reason) = &report.semantics_tainted {
        text.push_str(&format!(
            "\n  semantics_tainted: {reason}\n  every {} session is blocked until \
             `aethyme broker advanced proof project {} repin-semantics`",
            report.lane.as_str(),
            report.lane.as_str()
        ));
    }
    for project in &report.projects {
        text.push_str(&format!(
            "\n  {} {} ({} open decision(s)) {}",
            project.name,
            project.state.as_str(),
            project.open_decisions.len(),
            project.workdir
        ));
        for decision in &project.open_decisions {
            text.push_str(&format!("\n    {} {}", decision.id, decision.question));
        }
    }
    text
}

fn render_run(report: &proof_lane::ProjectReport) -> String {
    let mut text = format!(
        "Proof {} project {}: {} ({}).",
        report.lane.as_str(),
        report.project,
        report.status,
        report.action
    );
    if let Some(key) = report.budget_refused {
        text.push_str(&format!(
            "\n  refused by [proof.{}.budget] {key}",
            report.lane.as_str()
        ));
    }
    if let Some(row) = &report.row {
        text.push_str(&format!(
            "\n  session {} in {} ms, {} tokens",
            row.outcome.as_str(),
            row.wall_ms,
            row.tokens.total()
        ));
    }
    if let Some(state) = report.state_after.or(report.state_before) {
        text.push_str(&format!("\n  state: {}", state.as_str()));
    }
    for decision in &report.open_decisions {
        text.push_str(&format!("\n  open {} {}", decision.id, decision.question));
    }
    if report.status == "awaiting_decision" {
        text.push_str("\n  answer these in DECISIONS.md (mark the entry [ruled]), then resume");
    }
    if report.pinned_changed {
        text.push_str(&format!(
            "\n  pinned_changed: {}",
            report.pinned_changed_paths.join(", ")
        ));
    }
    if !report.pinned_modified_during_session.is_empty() {
        text.push_str(&format!(
            "\n  owner-only files changed DURING the session: {}",
            report.pinned_modified_during_session.join(", ")
        ));
    }
    if let Some(error) = &report.error {
        text.push_str(&format!("\n  error: {error}"));
    }
    text
}

fn render_repin(report: &proof_lane::RepinReport) -> String {
    let mut text = format!("Proof flight semantics: {}.", report.status);
    if let Some(cleared) = &report.cleared {
        text.push_str(&format!("\n  cleared: {cleared}"));
    }
    if let Some(digest) = &report.digest {
        text.push_str(&format!("\n  pinned digest: {digest}"));
    }
    if let Some(error) = &report.error {
        text.push_str(&format!("\n  error: {error}"));
    }
    text
}

fn metric_details(report: &proof_lane::ProjectReport) {
    let row = report.row.as_ref();
    super::telemetry::set_command_metric_details(serde_json::json!({
        "lane": report.lane.as_str(),
        "action": report.action,
        "status": report.status,
        "state_before": report.state_before.map(proof_lane::ProjectState::as_str),
        "state_after": report.state_after.map(proof_lane::ProjectState::as_str),
        "outcome": row.map(|row| row.outcome.as_str()),
        "tokens_in": row.map_or(0, |row| row.tokens.input),
        "tokens_out": row.map_or(0, |row| row.tokens.output),
        "files_written": report.refresh.as_ref().map_or(0, |refresh| refresh.files_written),
        "files_removed": report.refresh.as_ref().map_or(0, |refresh| refresh.files_removed),
        "pinned_changed": report.pinned_changed,
        "open_decisions": report.open_decisions.len(),
    }));
}

pub(super) fn run_project(
    parsed: &Parsed,
    config: &ProofConfig,
    main_root: &Path,
    cwd: &Path,
) -> Result<(), UsageError> {
    let args = &parsed.positional;
    let (Some(lane), Some(action)) = (
        args.get(1).and_then(|lane| ProjectLane::parse(lane)),
        args.get(2).map(String::as_str),
    ) else {
        return Err(UsageError::Message(USAGE.into()));
    };
    let name = args.get(3).map(String::as_str);
    if action == "repin-semantics" && lane == ProjectLane::Flight && name.is_none() {
        let report = proof_lane::repin_semantics(config, main_root);
        return print(parsed.json, &report, || render_repin(&report));
    }
    if args.len() > 4 {
        return Err(UsageError::Message(USAGE.into()));
    }
    match (action, name) {
        ("list", None) => {
            let report = proof_lane::list_projects(config, main_root, lane);
            print(parsed.json, &report, || render_list(&report))
        }
        ("status", name) => {
            let mut report = proof_lane::list_projects(config, main_root, lane);
            if let Some(name) = name {
                report.projects.retain(|project| project.name == name);
                if report.enabled && report.projects.is_empty() {
                    return Err(UsageError::Message(format!(
                        "[proof.{}] has no project named {name:?}",
                        lane.as_str()
                    )));
                }
            }
            print(parsed.json, &report, || render_list(&report))
        }
        ("start" | "resume", Some(name)) => {
            let action = if action == "start" {
                ProjectAction::Start
            } else {
                ProjectAction::Resume
            };
            if parsed.detach && lane.config(config).enabled {
                let spawned = proof_lane::spawn_project_detached(
                    main_root,
                    (lane, name),
                    action,
                    parsed.head.as_deref(),
                );
                let value = match &spawned {
                    Ok(log) => serde_json::json!({"status": "spawned", "log": log}),
                    Err(reason) => serde_json::json!({"status": "skipped", "reason": reason}),
                };
                return print(parsed.json, &value, || match spawned {
                    Ok(log) => {
                        format!("Proof project session started in the background; log: {log}")
                    }
                    Err(reason) => format!("Proof project session not started: {reason}"),
                });
            }
            let request = ProjectRequest {
                main_root: main_root.to_path_buf(),
                checkout: cwd.to_path_buf(),
                lane,
                name: name.to_string(),
                action,
                head: parsed.head.clone(),
            };
            let report = proof_lane::run_project(config, &request);
            metric_details(&report);
            print(parsed.json, &report, || render_run(&report))
        }
        _ => Err(UsageError::Message(USAGE.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Parsed {
        let public: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let resolution = super::super::surface::resolve(&public);
        assert!(resolution.refusal.is_none(), "{args:?}");
        super::super::parse(&resolution.args[1..]).expect("the command parses")
    }

    #[test]
    fn project_arguments_and_flags_parse() {
        let start = parsed(&[
            "advanced", "proof", "project", "flight", "start", "parser", "--head", "abc",
            "--detach", "--json",
        ]);
        assert_eq!(start.positional, ["project", "flight", "start", "parser"]);
        assert_eq!(start.head.as_deref(), Some("abc"));
        assert!(start.detach && start.json);
        let stats = parsed(&[
            "advanced", "proof", "stats", "--lane", "cert", "--window", "7d",
        ]);
        assert_eq!(stats.lane.as_deref(), Some("cert"));
        assert!(
            super::super::parse(&["--lane".to_string()]).is_err(),
            "--lane needs a value"
        );
    }

    #[test]
    fn a_malformed_project_command_prints_the_usage() {
        let config = ProofConfig::default();
        let root = Path::new("/nonexistent");
        for args in [
            &["advanced", "proof", "project"][..],
            &["advanced", "proof", "project", "breeze", "list"],
            &["advanced", "proof", "project", "flight", "dance"],
            &["advanced", "proof", "project", "flight", "start"],
            &["advanced", "proof", "project", "flight", "list", "a", "b"],
        ] {
            let error = run_project(&parsed(args), &config, root, root).unwrap_err();
            assert!(
                matches!(&error, UsageError::Message(message) if message.starts_with("usage:")),
                "{args:?}: {error:?}"
            );
        }
    }

    #[test]
    fn a_disabled_lane_answers_from_the_config_alone() {
        let config = ProofConfig::default();
        let root = Path::new("/nonexistent/never/read");
        for args in [
            &["advanced", "proof", "project", "flight", "list", "--json"][..],
            &["advanced", "proof", "project", "cert", "status", "--json"],
            &[
                "advanced", "proof", "project", "cert", "start", "parser", "--json",
            ],
            &[
                "advanced", "proof", "project", "flight", "resume", "parser", "--detach",
            ],
        ] {
            run_project(&parsed(args), &config, root, root).unwrap();
        }
        assert!(!root.exists());
    }
}

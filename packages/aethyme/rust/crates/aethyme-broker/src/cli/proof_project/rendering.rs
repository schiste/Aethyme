//! The text of a project run.

use super::*;

pub(super) fn render_list(report: &proof_lane::ProjectListReport) -> String {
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

pub(super) fn render_run(report: &proof_lane::ProjectReport) -> String {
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

pub(super) fn render_repin(report: &proof_lane::RepinReport) -> String {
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

pub(super) fn metric_details(report: &proof_lane::ProjectReport) {
    let row = report.row.as_ref();
    super::super::telemetry::set_command_metric_details(serde_json::json!({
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

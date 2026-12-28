//! The gates a session's diff affects, and the semantic advice beside them.

use super::*;

pub(super) fn gates_affected(parsed: &Parsed) -> Result<(), UsageError> {
    let session = parsed.session.ok_or(UsageError::Message(
        "gates affected requires --session <id>".into(),
    ))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.affected_gates_with_timings(session)?;
    super::super::telemetry::set_command_metric_details(serde_json::json!({
        "phase_timings_ms": report.phase_timings_ms,
        "phase_budget_ms": report.phase_budget_ms,
        "over_budget_phases": report.over_budget_phases,
    }));
    if parsed.json {
        print_affected_json(&report, parsed.timings)?;
    } else {
        print_affected_text(report);
    }
    Ok(())
}

fn print_affected_json(
    report: &crate::broker::AffectedGatesReport,
    timings: bool,
) -> Result<(), UsageError> {
    let selected_gates: Vec<_> = report
        .selected_gates
        .iter()
        .map(|(gate, why)| serde_json::json!({"gate": gate, "triggered_by": why}))
        .collect();
    // The bare selection array is the established `--json`
    // contract; the timing object is opt-in so existing parsers
    // keep working.
    if timings {
        let output = serde_json::json!({
            "selected_gates": selected_gates,
            "phase_timings_ms": report.phase_timings_ms,
            "phase_budget_ms": report.phase_budget_ms,
            "over_budget_phases": report.over_budget_phases,
        });
        out!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        out!("{}", serde_json::to_string_pretty(&selected_gates)?);
        if !report.over_budget_phases.is_empty() {
            eprintln!(
                "Warning: gates affected phase(s) exceeded the {} ms budget: {}",
                report.phase_budget_ms,
                report.over_budget_phases.join(", ")
            );
        }
    }
    Ok(())
}

fn print_affected_text(report: crate::broker::AffectedGatesReport) {
    if report.selected_gates.is_empty() {
        out!("No gates affected by this session's diff.");
    } else {
        for (gate, why) in report.selected_gates {
            match why {
                Some(path) => out!("{gate}  (triggered by {path})"),
                None => out!("{gate}  (always runs)"),
            }
        }
    }
    if !report.over_budget_phases.is_empty() {
        out!(
            "Warning: gates affected phase(s) exceeded the {} ms budget: {}",
            report.phase_budget_ms,
            report.over_budget_phases.join(", ")
        );
    }
}

pub(super) fn gates_semantic(parsed: &Parsed) -> Result<(), UsageError> {
    let session = parsed.session.ok_or(UsageError::Message(
        "gates semantic requires --session <id>".into(),
    ))?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.semantic_gate_advice(session)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_semantic_gate_advice(&report);
    }
    Ok(())
}

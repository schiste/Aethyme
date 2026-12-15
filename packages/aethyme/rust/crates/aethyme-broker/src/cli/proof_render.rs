//! Human-readable output of the `proof` verbs.

use crate::proof_lane;

pub(super) fn render_plan(plan: &proof_lane::ProofPlan) -> String {
    if !plan.enabled {
        return "Proof lane is disabled ([proof] enabled = false).".into();
    }
    let mut text = format!(
        "Proof plan: {} target(s), {} skipped (changed symbols: {}).",
        plan.targets.len(),
        plan.skipped.len(),
        plan.changed_symbols_status
    );
    for target in &plan.targets {
        text.push_str(&format!(
            "\n  target {}:{}-{} {}",
            target.path,
            target.start_line,
            target.end_line,
            target
                .symbol_identity
                .as_deref()
                .unwrap_or(&target.node_ref)
        ));
    }
    for (reason, count) in plan.skipped_by_reason() {
        text.push_str(&format!("\n  skipped {reason}: {count}"));
    }
    text
}

pub(super) fn render_run(report: &proof_lane::ProofRunReport) -> String {
    let mut text = format!("Proof run: {}.", report.status);
    for row in &report.rows {
        text.push_str(&format!(
            "\n  {} {} {}{}",
            row.outcome.as_str(),
            row.path,
            row.symbol_identity.as_deref().unwrap_or(&row.node_ref),
            if row.replayed { " (replayed)" } else { "" }
        ));
    }
    if report.pending_recorded {
        text.push_str("\n  another run is in progress; this head is queued behind it");
    }
    if report.pending_claimed > 0 {
        text.push_str(&format!(
            "\n  ran {} queued request(s) left by other triggers",
            report.pending_claimed
        ));
    }
    if let Some(error) = &report.error {
        text.push_str(&format!("\n  error: {error}"));
    }
    text
}

pub(super) fn render_check(report: &proof_lane::ProofCheckReport) -> String {
    let mut text = format!(
        "Proof check {}: {}.",
        if report.passed { "passed" } else { "FAILED" },
        report.explanation
    );
    for row in &report.blocking {
        text.push_str(&format!(
            "\n  {}:{}-{} {} refuted and replayed; report: {}",
            row.path,
            row.head_start_line,
            row.head_end_line,
            row.symbol_identity.as_deref().unwrap_or(&row.node_ref),
            row.report_path.as_deref().unwrap_or("(none)")
        ));
    }
    text
}

pub(super) fn render_status(report: &proof_lane::ProofStatusReport) -> String {
    if !report.enabled {
        return "Proof lane is disabled ([proof] enabled = false).".into();
    }
    let mut text = format!(
        "Proof status: {} symbol(s), {} blocking refutation(s); today {} run(s) of {}, {} tokens of {}.",
        report.symbols.len(),
        report.blocking.len(),
        report.usage.runs_today,
        report.budget.max_runs_per_day,
        report.usage.tokens_today,
        report.budget.max_tokens_per_day
    );
    for symbol in &report.symbols {
        text.push_str(&format!(
            "\n  {} {} {} ({})",
            symbol.outcome.as_str(),
            symbol.path,
            symbol
                .symbol_identity
                .as_deref()
                .unwrap_or(&symbol.node_ref),
            symbol.freshness
        ));
    }
    text
}

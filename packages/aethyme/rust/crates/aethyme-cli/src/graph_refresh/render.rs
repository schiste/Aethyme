//! Human and JSON output for status, units and plans.

use super::*;

pub(super) fn render_status(status: &GraphStatusReport, json: bool) -> Result<(), String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(status).map_err(|error| error.to_string())?
        );
    } else {
        println!("Graph status for {}", status.canonical_repository);
        println!("  source HEAD: {}", short(&status.source.head_sha));
        println!("  fragments: {:?}", status.fragments.status);
        println!("  derived store: {:?}", status.derived_store.status);
        println!("  compatibility: {:?}", status.compatibility);
        println!(
            "  coverage: {} (safe to use: {})",
            status.coverage.coverage_mode, status.coverage.safe_to_use
        );
        for gap in &status.coverage.gaps {
            println!("  coverage gap: {gap}");
        }
        println!(
            "  majority languages have observed question prerequisites: {}",
            status.question_capabilities.majority_has_observed_question
        );
        println!(
            "  capability counts do not authorize CI selection; inspect bounded query completeness"
        );
        println!("  transport healthy: {}", status.transport_healthy);
        println!("  healthy: {}", status.healthy);
        println!("  action required: {}", status.action_required);
        render_performance_text(&status.performance);
        println!("  next: {}", status.next_action);
    }
    Ok(())
}

pub(super) fn render_units_text(page: &GraphUnitsPage) {
    println!(
        "Graph units for {} ({} item(s), coverage {}, safe to use: {})",
        short(&page.source_revision),
        page.items.len(),
        page.coverage_mode,
        page.safe_to_use
    );
    for unit in &page.items {
        println!(
            "  {}:{}-{} {} {} {}",
            unit.path,
            unit.start.line,
            unit.end.line,
            unit.kind,
            unit.symbol_identity.as_deref().unwrap_or("<anonymous>"),
            unit.content_digest
        );
    }
    if page.next_cursor.is_some() {
        println!("  next cursor: available");
    }
}

pub(super) fn render_plan_text(plan: &GraphRefreshPlan) {
    println!("Graph refresh plan for {}", plan.canonical_repository);
    println!("  source HEAD: {}", plan.source.head_sha);
    println!("  tree: {}", plan.source.tree_sha);
    println!("  policy: {}", plan.policy.policy_sha256);
    println!("  fragment writes: {}", plan.changes.len());
    println!("  derived store: {:?}", plan.derived_store.action);
    println!("  safe: {}", plan.safe_to_execute);
    render_performance_text(&plan.performance);
    for blocker in &plan.blockers {
        println!("  blocker: {blocker}");
    }
    println!("  plan SHA-256: {}", plan.plan_sha256);
    println!("  next: {}", plan.next_action);
}

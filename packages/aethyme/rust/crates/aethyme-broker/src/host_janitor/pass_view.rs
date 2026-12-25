//! How a pass report is printed.

use super::*;

pub(super) fn print_pass(report: &PassReport) {
    let tier = report.tier.map_or(0, Tier::number);
    let decision = report.decision.map_or("unknown".to_string(), |decision| {
        serde_json::to_value(decision)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default()
    });
    println!(
        "host janitor{}: tier {tier}, {decision}; free {} -> {}; reclaimed {}{}",
        if report.dry_run { " (dry run)" } else { "" },
        optional_human(report.free_before_bytes),
        optional_human(report.free_after_bytes),
        human(report.bytes_reclaimed),
        if report.budget_exhausted {
            "; stopped at its time budget"
        } else {
            ""
        }
    );
    for (rule, totals) in &report.rules {
        println!(
            "  {rule}: {} candidates ({}), removed {} ({}), kept {}",
            totals.candidates,
            human(totals.candidate_bytes),
            totals.removed,
            human(totals.bytes_reclaimed),
            totals.kept
        );
    }
    for tool in &report.tools {
        println!("  tool {}: {}", tool.step, tool.outcome);
    }
    for turn in &report.repositories {
        println!(
            "  repository {}: sweep {}{}",
            turn.repository.display(),
            turn.sweep,
            turn.drain
                .as_ref()
                .map_or_else(String::new, |drain| format!(", trash drain {drain}"))
        );
    }
    let mut largest = report.candidates.clone();
    largest.sort_by_key(|candidate| std::cmp::Reverse(candidate.bytes));
    for candidate in largest.iter().take(10) {
        println!(
            "  {} {} {}",
            if report.dry_run {
                "would remove"
            } else {
                "removed"
            },
            human(candidate.bytes),
            candidate.path.display()
        );
    }
    if let Some(top) = &report.top_consumers {
        println!("  free space is critical; largest directories:");
        for consumer in top {
            println!("    {} {}", human(consumer.bytes), consumer.path.display());
        }
    }
    for error in &report.errors {
        println!("  Error: {error}");
    }
}

pub(super) fn pass_json(report: &PassReport) -> serde_json::Value {
    let mut report = report.clone();
    report.candidates.truncate(CLI_LIST_LIMIT);
    report.skipped.truncate(CLI_LIST_LIMIT);
    serde_json::to_value(report).unwrap_or_default()
}

//! `resources costs`: what agents' commands used.

use super::*;
use crate::command_costs::words::{memory, time};
use crate::command_costs::{CommandSummary, Score};

pub(super) fn resources_costs(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() > 2 {
        return Err(UsageError::Message(
            "resources costs takes at most one text to look for in command names".into(),
        ));
    }
    let days = parsed.days.unwrap_or(7);
    let filter = parsed.positional.get(1).map(String::as_str);
    let mut rows = crate::command_costs::report(days, parsed.all, filter);
    let total = rows.len();
    let limit = parsed.limit.and_then(|limit| usize::try_from(limit).ok());
    rows.truncate(limit.unwrap_or(20));
    let rehearsal = crate::command_costs::queue_rehearsal(days, parsed.all);
    if parsed.json {
        out!(
            "{}",
            serde_json::json!({
                "days": days,
                "commands_total": total,
                "commands": rows,
                "queue_rehearsal": rehearsal,
            })
        );
        return Ok(());
    }
    if rows.is_empty() {
        out!("No measured commands yet. Aethyme measures agents' shell commands on macOS.");
        return Ok(());
    }
    out!("Runs  Usual peak  Highest  Processor time  Usual time  Command");
    for row in &rows {
        print_row(row, parsed.all);
    }
    if total > rows.len() {
        out!("{} more: raise --limit", total - rows.len());
    }
    if let Some(rehearsal) = rehearsal {
        out!("Rehearsal of a queue rule. Nothing is refused; if commands were sent to the queue");
        print_score("after one recent heavy run:", &rehearsal.ever);
        print_score(
            "when half of the recent runs were heavy:",
            &rehearsal.usually,
        );
    }
    Ok(())
}

fn print_score(rule: &str, score: &Score) {
    out!(
        "  {rule} {} rightly, {} for nothing, {} heavy ones missed",
        score.heavy,
        score.light,
        score.missed
    );
}

fn print_row(row: &CommandSummary, everywhere: bool) {
    let place = row
        .repository
        .as_deref()
        .and_then(|path| path.rsplit('/').next())
        .filter(|_| everywhere)
        .map(|name| format!(" ({name})"))
        .unwrap_or_default();
    out!(
        "{:>4}  {:>10}  {:>7}  {:>14}  {:>10}  {}{place}",
        row.runs,
        memory(row.usual_peak_mib),
        memory(row.highest_peak_mib),
        time(row.total_cpu_ms),
        time(row.usual_wall_ms),
        row.command
    );
    for suggestion in &row.suggestions {
        out!("      - {suggestion}");
    }
}

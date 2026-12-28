//! The merge queue, running submits and terminal history.

use super::*;

pub(super) fn print_current_queue(status: &crate::StatusView) {
    let current_queue = status
        .queue
        .iter()
        .filter(|entry| queue_status_is_current(entry.status))
        .collect::<Vec<_>>();
    if !current_queue.is_empty() {
        out!();
        out!("Current merge queue:");
        out!("{:<4} {:<4} {:<11} HEAD", "QID", "SID", "QSTATUS");
        for entry in current_queue {
            out!(
                "{:<4} {:<4} {:<11} {}",
                entry.id,
                entry.session_id,
                entry.status.as_str(),
                &entry.head_commit[..12.min(entry.head_commit.len())]
            );
        }
    }
}

pub(super) fn print_submits(status: &crate::StatusView) {
    if !status.in_flight_submits.is_empty() {
        out!();
        out!("Submits in progress:");
        for submit in &status.in_flight_submits {
            let mut line = format!(
                "  session {}: {} for {} (total {}",
                submit.session_id,
                submit.phase,
                crate::submit_progress::duration_label(submit.phase_elapsed_ms),
                crate::submit_progress::duration_label(submit.elapsed_ms)
            );
            line.push_str(&format!(
                ", last progress {} ago)",
                crate::submit_progress::duration_label(submit.last_progress_age_ms)
            ));
            if !submit.alive {
                line.push_str(" -- process gone");
            } else if submit.possibly_stalled {
                line.push_str(" -- possibly stalled");
            }
            out!("{line}");
            if let Some(position) = &submit.position {
                out!(
                    "    {}",
                    crate::submit_progress::describe_position(position)
                );
            }
            if !submit.last_progress.is_empty() {
                out!("    last: {}", submit.last_progress);
            }
        }
    }
}

pub(super) fn print_history_and_delivery(status: &crate::StatusView) {
    let terminal_counts = &status.queue_history.terminal_counts;
    if !terminal_counts.is_empty() {
        let total = terminal_counts.iter().map(|item| item.count).sum::<usize>();
        let summary = terminal_counts
            .iter()
            .map(|item| format!("{} {}", item.status.as_str(), item.count))
            .collect::<Vec<_>>()
            .join(", ");
        out!();
        out!(
            "Queue history: {total} terminal {} ({summary}).",
            plural(total, "entry", "entries")
        );
        out!("  inspect: {}", status.queue_history.command);
    }
    if status.advisory_delivery.shown_advisories > 0 {
        out!();
        out!(
            "Advisory delivery: {} shown, {} actioned, {} displays.",
            status.advisory_delivery.shown_advisories,
            status.advisory_delivery.actioned_advisories,
            status.advisory_delivery.total_shows,
        );
        out!("  inspect: aethyme broker advanced advisories metrics");
    }
}

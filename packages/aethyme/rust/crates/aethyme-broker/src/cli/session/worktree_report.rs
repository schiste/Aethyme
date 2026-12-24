//! The worktree report.

use super::*;

/// Print the worktree report: what holds work that exists nowhere else, first.
///
/// The summary leads with bytes that cannot be reclaimed by any policy, because
/// that is the number a reader acts on -- every other figure in a storage
/// report is already answerable by `broker storage`.
pub(in super::super) fn render_worktree_report(report: &crate::WorktreeReport) {
    if report.rows.is_empty() {
        if report.deferred_checks.is_empty() {
            out!("No worktrees on this host.");
        } else {
            out!(
                "No worktrees were confirmed before the report budget ended. Deferred checks: {}.",
                report.deferred_checks.join(", ")
            );
        }
        return;
    }
    out!(
        "{} worktree(s), {}. {} hold work that exists nowhere else ({}).",
        report.rows.len(),
        human_bytes(report.total_bytes),
        report.unique_work_count,
        human_bytes(report.unique_work_bytes),
    );
    if report.unique_work_count > 0 {
        out!("No cleanup can reclaim those; each needs a push-or-discard decision.");
    }
    if report.unmeasured_count > 0 {
        out!(
            "Sizes are floors: {} worktree(s) were not measured within the {} s budget. \
             `aethyme broker advanced worktrees --measure` walks every one.",
            report.unmeasured_count,
            crate::WORKTREE_REPORT_SIZE_BUDGET.as_secs()
        );
    }
    if !report.deferred_checks.is_empty() {
        out!("Deferred checks: {}.", report.deferred_checks.join(", "));
    }
    out!();
    for row in &report.rows {
        let state = match &row.work {
            crate::WorkState::Uncommitted { files } => {
                format!("uncommitted ({files} file(s))")
            }
            crate::WorkState::Unpushed { commits } => {
                format!("unpushed ({commits} commit(s))")
            }
            crate::WorkState::Recoverable => "recoverable".to_string(),
            crate::WorkState::NotACheckout => "not a checkout".to_string(),
            crate::WorkState::PrunableRegistration => "prunable registration".to_string(),
            crate::WorkState::NotInspected => {
                "not inspected; treat as holding unique work".to_string()
            }
        };
        let idle = row
            .idle_days
            .map(|days| format!("{days}d idle"))
            .unwrap_or_else(|| "-".to_string());
        let git = match (row.git.as_ref(), row.git_registered, row.git_error.as_ref()) {
            (Some(git), _, _) => {
                let mut flags = Vec::new();
                if git.detached {
                    flags.push("detached");
                }
                if git.locked {
                    flags.push("locked");
                }
                if git.prunable {
                    flags.push("prunable");
                }
                if flags.is_empty() {
                    String::new()
                } else {
                    format!("  [git: {}]", flags.join(", "))
                }
            }
            (None, Some(false), _) => "  [git: unregistered]".to_string(),
            (None, _, Some(error)) => {
                let reason = error.split_whitespace().collect::<Vec<_>>().join(" ");
                format!("  [git state unknown: {reason}]")
            }
            _ => String::new(),
        };
        out!(
            "  {:<22} {:>9}  {:<26} {:<10} {}{}{}",
            truncate(&row.repository, 22),
            match row.size {
                crate::SizeSource::Unmeasured => "?".to_string(),
                _ => human_bytes(row.bytes),
            },
            state,
            idle,
            row.branch.as_deref().unwrap_or("-"),
            if row.live { "  [live session]" } else { "" },
            git,
        );
    }
}

pub(super) fn scanner_boundary_summary(preferred_outside_repository: bool) -> &'static str {
    if preferred_outside_repository {
        "outside the repository"
    } else {
        "not verified outside the repository"
    }
}

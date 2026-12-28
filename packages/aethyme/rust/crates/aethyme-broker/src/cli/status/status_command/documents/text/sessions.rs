//! Live sessions and the paths they claimed.

use super::*;

pub(super) fn print_sessions(status: &crate::StatusView) {
    out!();
    if status.agents.is_empty() {
        out!("No live sessions.");
    } else {
        out!(
            "{:<4} {:<8} {:<8} {:<30} {:<24} TASK",
            "ID",
            "STATUS",
            "ORIGIN",
            "REPO / TAB / PROVIDER",
            "BRANCH"
        );
        for view in &status.agents {
            let context = view.session.context_label().unwrap_or_else(|| "-".into());
            out!(
                "{:<4} {:<8} {:<8} {:<30} {:<24} {}",
                view.session.id,
                view.derived_status.as_str(),
                view.session.origin.as_str(),
                context,
                view.session.branch,
                view.session.task.as_deref().unwrap_or("-"),
            );
        }
    }
}

pub(super) fn print_explicit_leases(status: &crate::StatusView) {
    let explicit_leases = status
        .leases
        .iter()
        .filter(|lease| lease.kind == crate::LeaseKind::Explicit)
        .collect::<Vec<_>>();
    if !explicit_leases.is_empty() {
        out!();
        out!("Planned explicit leases:");
        for lease in explicit_leases {
            out!("  session {}: {}", lease.session_id, lease.path);
        }
    }
}

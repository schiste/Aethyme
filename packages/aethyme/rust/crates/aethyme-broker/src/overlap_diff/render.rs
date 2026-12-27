//! Rendering the changes and marking them shown.

use super::*;

/// Replace a change this session was already shown with a pointer to it. A
/// report with nothing to compare (declared only, unavailable) always shows.
pub(crate) fn mark_shown(report: &mut OverlapChanges, seen: &mut SeenState) {
    let Some(digest) = &report.digest else {
        return;
    };
    let key = format!(
        "overlap-diff|{}|{}|{digest}",
        report.session_id,
        report.paths.join(",")
    );
    if !seen.first_time(&key) {
        report.state = OverlapChangesState::AlreadyShown;
        report.committed = None;
        report.uncommitted = None;
        report.untracked = Vec::new();
        report.omitted_lines = 0;
    }
}

/// `| ` opens every line of the other agent's text, so nothing inside it can
/// close the block or read as this broker speaking.
fn fence(lines: &mut Vec<String>, indent: &str, label: &str, body: &str) {
    lines.push(format!("{indent}| {label}:"));
    lines.extend(body.lines().map(|line| format!("{indent}| {line}")));
}

/// The human form, already indented by `indent`.
pub fn render(report: &OverlapChanges, indent: &str) -> String {
    let session = report.session_id;
    let paths = report.paths.join(", ");
    let mut lines = Vec::new();
    match report.state {
        OverlapChangesState::Changes => {
            let base = report
                .base
                .as_deref()
                .map(|base| base.chars().take(12).collect::<String>())
                .unwrap_or_default();
            lines.push(format!(
                "{indent}session {session}'s changes to {paths} since {base} ({}):",
                report.notice
            ));
            if let Some(committed) = &report.committed {
                fence(&mut lines, indent, "committed", committed);
            }
            if let Some(uncommitted) = &report.uncommitted {
                fence(
                    &mut lines,
                    indent,
                    "uncommitted, and may still change",
                    uncommitted,
                );
            }
            if !report.untracked.is_empty() {
                fence(
                    &mut lines,
                    indent,
                    "new and not yet added",
                    &report.untracked.join("\n"),
                );
            }
            if report.omitted_lines > 0 {
                lines.push(format!(
                    "{indent}{} more lines not shown; see all: {}",
                    report.omitted_lines,
                    report.see_all.as_deref().unwrap_or("")
                ));
            }
        }
        OverlapChangesState::AlreadyShown => lines.push(format!(
            "{indent}session {session}'s changes to {paths} are unchanged since you were shown them; see them: {}",
            report.see_all.as_deref().unwrap_or("")
        )),
        OverlapChangesState::DeclaredOnly => {
            lines.push(format!(
                "{indent}session {session} has only declared intent on {paths}; it has changed nothing there yet."
            ));
            if let Some(task) = &report.task {
                fence(
                    &mut lines,
                    indent,
                    &format!("its task ({})", report.notice),
                    task,
                );
            }
        }
        OverlapChangesState::NoCurrentChanges => lines.push(format!(
            "{indent}session {session} has no current change to {paths}."
        )),
        OverlapChangesState::Unavailable => lines.push(format!(
            "{indent}session {session}'s changes to {paths} could not be read: {}",
            report.reason.as_deref().unwrap_or("unknown reason")
        )),
    }
    lines.join("\n")
}

/// Holders beyond [`MAX_HOLDERS`] are named, not read.
pub(crate) fn over_limit(request: &HolderRequest) -> OverlapChanges {
    unavailable(
        request,
        format!(
            "only the first {MAX_HOLDERS} sessions are read; see it with `git -C {} diff`",
            crate::broker::shell_quote(&request.worktree)
        ),
    )
}

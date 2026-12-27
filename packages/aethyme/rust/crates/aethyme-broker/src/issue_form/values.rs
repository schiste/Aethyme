//! The value each form field takes.

use super::*;

pub(super) fn mapped_value(
    id: &str,
    kind: IssueFormFieldKind,
    item: &IssueFormItem,
    inspection: &ReportInspection,
) -> Option<String> {
    if !matches!(
        kind,
        IssueFormFieldKind::Input | IssueFormFieldKind::Textarea | IssueFormFieldKind::Dropdown
    ) {
        return None;
    }
    let value = match id {
        "summary" | "problem" | "description" => inspection.report.title.clone(),
        "kind" | "report_kind" => inspection.report.kind.as_str().to_string(),
        "digest" | "report_digest" => inspection.summary.digest.clone(),
        "version" | "aethyme_version" => render_version(&inspection.report),
        "environment" | "platform" => render_environment(&inspection.report),
        "session" | "session_details" => render_session(&inspection.report.snapshot)?,
        "task" => inspection
            .report
            .snapshot
            .session
            .as_ref()
            .and_then(|session| session.task.clone())?,
        "failure" | "last_failure" | "logs" | "logs_or_output" => {
            render_last_failure(&inspection.report.snapshot)?
        }
        "gates" | "gate_results" => render_gates(&inspection.report.snapshot)?,
        "operations" => render_operations(&inspection.report.snapshot)?,
        "recent_events" | "events" => render_events(&inspection.report.snapshot)?,
        "diagnostics" | "report" | "report_snapshot" => render_diagnostics(inspection),
        _ => return None,
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return None;
    }
    if kind == IssueFormFieldKind::Dropdown {
        return item
            .attributes
            .options
            .iter()
            .find(|option| option.label().eq_ignore_ascii_case(&value))
            .map(|option| option.label().to_string());
    }
    Some(value)
}

fn render_version(report: &ReportDocument) -> String {
    match report.snapshot.build.commit.as_deref() {
        Some(commit) => format!("{} ({commit})", report.snapshot.build.version),
        None => report.snapshot.build.version.clone(),
    }
}

pub(super) fn render_environment(report: &ReportDocument) -> String {
    format!(
        "- Aethyme: {}\n- OS: {}\n- Architecture: {}",
        render_version(report),
        report.snapshot.platform.os,
        report.snapshot.platform.arch
    )
}

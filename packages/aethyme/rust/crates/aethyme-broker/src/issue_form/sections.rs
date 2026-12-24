//! The operation, event and diagnostic sections.

use super::*;

pub(super) fn render_operations(snapshot: &ReportSnapshot) -> Option<String> {
    (!snapshot.operations.is_empty()).then(|| {
        snapshot
            .operations
            .iter()
            .map(|operation| {
                format!(
                    "- Operation {}: {} {} on `{}` — {}",
                    operation.id,
                    operation.provider.as_str(),
                    operation.effect.as_str(),
                    operation.repository,
                    operation.status.as_str()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub(super) fn render_events(snapshot: &ReportSnapshot) -> Option<String> {
    (!snapshot.recent_event_types.is_empty()).then(|| {
        snapshot
            .recent_event_types
            .iter()
            .map(|event| format!("- `{}` at {}", event.kind, event.recorded_at))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub(super) fn render_diagnostics(inspection: &ReportInspection) -> String {
    let mut value = format!(
        "- Report kind: {}\n- Report digest: `{}`\n{}",
        inspection.report.kind.as_str(),
        inspection.summary.digest,
        render_environment(&inspection.report)
    );
    if let Some(session) = render_session(&inspection.report.snapshot) {
        write!(value, "\n- Session:\n{}", indent_markdown(&session, "  "))
            .expect("writing to String cannot fail");
    }
    if let Some(failure) = render_last_failure(&inspection.report.snapshot) {
        write!(value, "\n- Last known failure: {failure}").expect("writing to String cannot fail");
    }
    value
}

pub(super) fn append_static_markdown(markdown: &mut String, value: &str) {
    markdown.push_str(value.trim());
    markdown.push_str("\n\n");
}

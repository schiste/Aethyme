//! Rendering a report as Markdown.

use super::*;

pub fn render_quality_report(report: &QualityReport) -> String {
    let redacted = report.redacted();
    let mut out = String::new();
    let _ = writeln!(out, "{QUALITY_REPORT_SECTION_MARKER}");
    let _ = writeln!(out, "### Aethyme quality report");
    let _ = writeln!(out);
    let has_incomplete_gate = redacted.gates.iter().any(|gate| {
        matches!(
            gate.status,
            QualityGateStatus::Skipped | QualityGateStatus::Cancelled
        )
    });
    // A green banner has to stand for evidence, and a report that ran no gates
    // has none. `gates: []` with everything zero validates and reached the
    // COMPLETE arm, so an empty route published a check mark for a revision
    // where nothing was measured.
    let banner = if redacted.status == QualityReportStatus::Complete && redacted.totals.gates == 0 {
        "⚠️ NO GATE EVIDENCE — nothing was measured for this revision"
    } else if redacted.status == QualityReportStatus::Complete
        && redacted.totals.failed == 0
        && !has_incomplete_gate
    {
        "✅ COMPLETE — advisory evidence only; required CI remains authoritative"
    } else if redacted.status == QualityReportStatus::Complete && redacted.totals.failed > 0 {
        "❌ COMPLETE WITH FAILURES — advisory evidence only; required CI remains authoritative"
    } else if redacted.status == QualityReportStatus::Complete {
        "⚠️ COMPLETE WITH INCOMPLETE GATES — advisory evidence only; required CI remains authoritative"
    } else {
        "⚠️ NEUTRAL — this report is not a certification or permission to reduce checks"
    };
    let _ = writeln!(out, "**{banner}**");
    let _ = writeln!(out);
    let _ = writeln!(out, "- Status: `{}`", redacted.status.as_str());
    let _ = writeln!(out, "- Source: `{}`", redacted.source.as_str());
    let _ = writeln!(out, "- Route: `{}`", redacted.route.as_str());
    let _ = writeln!(out, "- Head: `{}`", escape_inline(&redacted.revision));
    let _ = writeln!(out, "- Base: `{}`", escape_inline(&redacted.base_revision));
    let _ = writeln!(
        out,
        "- Scope: {} file(s), `{}`",
        redacted.scope.files,
        escape_inline(&redacted.scope.digest)
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "**Totals**");
    let _ = writeln!(
        out,
        "- Gates: {} ({} passed, {} failed, {} cached, {} skipped)",
        redacted.totals.gates,
        redacted.totals.passed,
        redacted.totals.failed,
        redacted.totals.cached,
        redacted.totals.skipped
    );
    let _ = writeln!(
        out,
        "- Duration: {} ms (queue {} ms)",
        redacted.totals.duration_ms, redacted.totals.queue_ms
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "**Gates**");
    if redacted.gates.is_empty() {
        let _ = writeln!(out, "- No gate evidence was produced.");
    } else {
        for gate in &redacted.gates {
            let _ = write!(
                out,
                "- `{}` — `{}` in {} ms (`{}`)",
                escape_inline(&gate.id),
                gate.status.as_str(),
                gate.duration_ms,
                gate.cache.as_str()
            );
            if let Some(rerun) = &gate.rerun {
                let _ = write!(out, "; rerun: `{}`", escape_inline(rerun));
            }
            if let Some(artifact) = &gate.artifact {
                let _ = write!(out, "; artifact: `{}`", escape_inline(artifact));
            }
            let _ = writeln!(out);
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "<sub>Report `{}` from runner `{}` under policy `{}`. Aethyme does not replace CI.</sub>",
        escape_inline(&redacted.provenance.report_digest),
        escape_inline(&redacted.provenance.runner_version),
        escape_inline(&redacted.provenance.policy_version)
    );
    if out.len() > QUALITY_REPORT_MAX_BODY_BYTES {
        let suffix = format!(
            "\n\n[report truncated by broker; inspect the source artifact]\n{QUALITY_REPORT_SECTION_END_MARKER}\n"
        );
        let limit = QUALITY_REPORT_MAX_BODY_BYTES.saturating_sub(suffix.len());
        let mut end = limit.min(out.len());
        while end > 0 && !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push_str(&suffix);
    } else {
        let _ = writeln!(out, "{QUALITY_REPORT_SECTION_END_MARKER}");
    }
    out
}

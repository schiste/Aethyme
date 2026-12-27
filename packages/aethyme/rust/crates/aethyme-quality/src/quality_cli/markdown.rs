//! The inspection Markdown report.

use super::quality_level;
use crate::model::{Finding, QualityInspection};

pub(super) fn format_markdown(
    report: &QualityInspection,
    rendered: &[Finding],
    full: bool,
) -> String {
    let mut lines = vec![
        "# Repository Quality Inspection".to_string(),
        String::new(),
        "> Advisory repository-quality suggestions only. Run `aethyme broker status readiness` for operational readiness.".to_string(),
        String::new(),
        format!("Repository: `{}`", report.repository_path),
        format!("Tracked/relevant files: {}/{}", report.tracked_file_count, report.relevant_file_count),
        format!("Findings: {} total ({} high, {} medium, {} low)", report.total_findings, report.high_count, report.medium_count, report.low_count),
        format!("Rendered: {}; omitted: {}", rendered.len(), report.total_findings.saturating_sub(rendered.len())),
        String::new(),
        "## Detector applicability".to_string(),
        String::new(),
    ];
    for detector in &report.detector_results {
        let status = if detector.applicability.is_applicable() {
            "executed"
        } else {
            "skipped"
        };
        lines.push(format!(
            "- `{}`: {} — {}",
            detector.detector_name,
            status,
            detector.applicability.reason()
        ));
    }
    lines.extend([
        String::new(),
        "## Quality suggestions".to_string(),
        String::new(),
    ]);
    for finding in rendered {
        let location = finding.line_number.map_or_else(
            || finding.file_path.clone(),
            |line| format!("{}:{line}", finding.file_path),
        );
        lines.push(format!(
            "- **{}** `{}` — {}",
            quality_level(finding.severity),
            location,
            finding.message
        ));
    }
    if rendered.is_empty() {
        lines.push("No suggestions from applicable detectors.".to_string());
    }
    let omitted = report.total_findings.saturating_sub(rendered.len());
    if omitted > 0 && !full {
        lines.extend([
            String::new(),
            format!("{omitted} findings omitted. Rerun with `--full` to render all findings."),
        ]);
    }
    lines.join("\n")
}

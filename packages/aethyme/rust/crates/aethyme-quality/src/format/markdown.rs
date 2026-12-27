//! The scorecard Markdown rendering.

use crate::model::{Finding, ScorecardReport};

/// Port of `MarkdownFormatter.format`.
pub fn format_markdown(report: &ScorecardReport) -> String {
    let mut lines: Vec<String> = Vec::new();

    lines.push("# AI-Readiness Scorecard Report".to_string());
    lines.push(String::new());
    lines.push(format!("**Scan ID:** `{}`", report.scan_id));
    lines.push(format!("**Repository:** `{}`", report.repository_path));
    lines.push(format!("**Timestamp:** {}", report.timestamp_display));
    lines.push(String::new());

    let score_emoji = score_emoji(report.score);
    lines.push(format!(
        "## Overall Score: {}/100 {}",
        report.score, score_emoji
    ));
    lines.push(String::new());

    lines.push("## Summary".to_string());
    lines.push(String::new());
    lines.push(format!("- **Total Findings:** {}", report.total_findings));
    lines.push(format!("- **Blockers:** {} 🔴", report.blocker_count));
    lines.push(format!("- **Warnings:** {} 🟡", report.warning_count));
    lines.push(format!("- **Info:** {} 🔵", report.info_count));
    lines.push(format!("- **Files Scanned:** {}", report.files_scanned));
    lines.push(format!(
        "- **Scan Time:** {:.0}ms",
        report.total_scan_time_ms
    ));
    lines.push(String::new());

    if !report.blockers.is_empty() {
        lines.push("## 🔴 Blockers".to_string());
        lines.push(String::new());
        lines.push("These issues **must** be fixed before agent deployment:".to_string());
        lines.push(String::new());
        for finding in &report.blockers {
            format_finding(finding, &mut lines);
        }
        lines.push(String::new());
    }

    if !report.warnings.is_empty() {
        lines.push("## 🟡 Warnings".to_string());
        lines.push(String::new());
        lines
            .push("These issues **should** be addressed for better agent performance:".to_string());
        lines.push(String::new());
        for finding in &report.warnings {
            format_finding(finding, &mut lines);
        }
        lines.push(String::new());
    }

    if !report.info.is_empty() {
        lines.push("## 🔵 Info".to_string());
        lines.push(String::new());
        lines.push("These suggestions may improve agent effectiveness:".to_string());
        lines.push(String::new());
        for finding in &report.info {
            format_finding(finding, &mut lines);
        }
        lines.push(String::new());
    }

    lines.push("## Detector Performance".to_string());
    lines.push(String::new());
    lines.push("| Detector | Findings | Time (ms) | Status |".to_string());
    lines.push("|----------|----------|-----------|--------|".to_string());
    for dr in &report.detector_results {
        let status = if dr.error.is_none() { "✅" } else { "❌" };
        lines.push(format!(
            "| {} | {} | {:.0} | {} |",
            dr.detector_name,
            dr.findings.len(),
            dr.execution_time_ms,
            status
        ));
    }
    lines.push(String::new());

    lines.push("## Recommendations".to_string());
    lines.push(String::new());
    if report.score >= 90 {
        lines.push("✨ **Excellent!** Your repository is well-prepared for AI agents.".to_string());
    } else if report.score >= 70 {
        lines
            .push("👍 **Good** - Address the warnings to improve agent effectiveness.".to_string());
    } else if report.score >= 50 {
        lines.push(
            "⚠️ **Needs Improvement** - Address blockers and warnings before deploying agents."
                .to_string(),
        );
    } else {
        lines.push(
            "🚨 **Critical** - Significant issues detected. Fix blockers immediately.".to_string(),
        );
    }
    lines.push(String::new());

    lines.join("\n")
}

/// Port of `MarkdownFormatter._format_finding`.
pub(super) fn format_finding(finding: &Finding, lines: &mut Vec<String>) {
    let mut location = finding.file_path.clone();
    // Python truthiness: `if finding.line_number:` — line 0 (never
    // produced) would be falsy; Some(0) matched for exactness.
    if let Some(n) = finding.line_number
        && n != 0
    {
        location.push_str(&format!(":{n}"));
    }

    lines.push(format!("### {}", finding.message));
    lines.push(String::new());
    lines.push(format!("- **Location:** `{location}`"));
    lines.push(format!("- **Detector:** `{}`", finding.detector));

    if let Some(evidence) = finding.evidence.as_deref()
        && !evidence.is_empty()
    {
        lines.push("- **Evidence:**".to_string());
        lines.push("  ```".to_string());
        lines.push(format!("  {evidence}"));
        lines.push("  ```".to_string());
    }

    if let Some(suggestion) = finding.suggestion.as_deref()
        && !suggestion.is_empty()
    {
        lines.push(format!("- **Suggestion:** {suggestion}"));
    }

    lines.push(String::new());
}

pub(super) fn score_emoji(score: i64) -> &'static str {
    if score >= 90 {
        "🌟"
    } else if score >= 70 {
        "✅"
    } else if score >= 50 {
        "⚠️"
    } else {
        "🚨"
    }
}

//! Which findings are rendered, and their quality level.

use crate::model::{Finding, QualityInspection, Severity};
use std::cmp::Ordering;

pub(super) fn rendered_findings(
    report: &QualityInspection,
    limit: usize,
    full: bool,
) -> Vec<Finding> {
    let mut findings = report.findings.clone();
    findings.sort_by(compare_findings);
    if !full {
        findings.truncate(limit);
    }
    findings
}

pub(super) fn compare_findings(left: &Finding, right: &Finding) -> Ordering {
    severity_rank(left.severity)
        .cmp(&severity_rank(right.severity))
        .then_with(|| left.detector.cmp(&right.detector))
        .then_with(|| left.file_path.cmp(&right.file_path))
        .then_with(|| left.line_number.cmp(&right.line_number))
        .then_with(|| left.message.cmp(&right.message))
}

pub(super) fn severity_rank(severity: Severity) -> u8 {
    match severity {
        Severity::Blocker => 0,
        Severity::Warning => 1,
        Severity::Info => 2,
    }
}

pub(super) fn quality_level(severity: Severity) -> &'static str {
    match severity {
        Severity::Blocker => "high",
        Severity::Warning => "medium",
        Severity::Info => "low",
    }
}

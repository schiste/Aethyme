//! The scorecard JSON rendering.

use crate::model::{Finding, ScorecardReport};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct JsonReport<'a> {
    scan_id: &'a str,
    repository: JsonRepository<'a>,
    timestamp: &'a str,
    score: i64,
    summary: JsonSummary,
    findings: JsonFindings<'a>,
    detectors: Vec<JsonDetector<'a>>,
    performance: JsonPerformance,
}

#[derive(Serialize)]
pub(super) struct JsonRepository<'a> {
    path: &'a str,
    id: Option<&'a str>,
    tenant_id: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct JsonSummary {
    total_findings: i64,
    blockers: i64,
    warnings: i64,
    info: i64,
}

#[derive(Serialize)]
pub(super) struct JsonFindings<'a> {
    blockers: Vec<JsonFinding<'a>>,
    warnings: Vec<JsonFinding<'a>>,
    info: Vec<JsonFinding<'a>>,
}

#[derive(Serialize)]
pub(super) struct JsonFinding<'a> {
    detector: &'a str,
    severity: &'a str,
    message: &'a str,
    file: &'a str,
    line: Option<i64>,
    evidence: Option<&'a str>,
    suggestion: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct JsonDetector<'a> {
    name: &'a str,
    findings_count: usize,
    execution_time_ms: f64,
    error: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct JsonPerformance {
    total_scan_time_ms: f64,
    files_scanned: i64,
}

pub(super) fn findings_json(findings: &[Finding]) -> Vec<JsonFinding<'_>> {
    findings
        .iter()
        .map(|finding| JsonFinding {
            detector: &finding.detector,
            severity: finding.severity.as_str(),
            message: &finding.message,
            file: &finding.file_path,
            line: finding.line_number,
            evidence: finding.evidence.as_deref(),
            suggestion: finding.suggestion.as_deref(),
        })
        .collect()
}

/// The `--format json` scorecard report (2-space indent, no trailing
/// newline).
pub fn format_json(report: &ScorecardReport) -> String {
    let json = JsonReport {
        scan_id: &report.scan_id,
        repository: JsonRepository {
            path: &report.repository_path,
            id: report.repository_id.as_deref(),
            tenant_id: report.tenant_id.as_deref(),
        },
        timestamp: &report.timestamp_iso,
        score: report.score,
        summary: JsonSummary {
            total_findings: report.total_findings,
            blockers: report.blocker_count,
            warnings: report.warning_count,
            info: report.info_count,
        },
        findings: JsonFindings {
            blockers: findings_json(&report.blockers),
            warnings: findings_json(&report.warnings),
            info: findings_json(&report.info),
        },
        detectors: report
            .detector_results
            .iter()
            .map(|dr| JsonDetector {
                name: &dr.detector_name,
                findings_count: dr.findings.len(),
                execution_time_ms: dr.execution_time_ms,
                error: dr.error.as_deref(),
            })
            .collect(),
        performance: JsonPerformance {
            total_scan_time_ms: report.total_scan_time_ms,
            files_scanned: report.files_scanned,
        },
    };
    serde_json::to_string_pretty(&json).expect("scorecard report serializes")
}

//! The inspection JSON report.

use super::quality_level;
use crate::model::{Finding, QualityInspection};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct JsonInspection<'a> {
    schema_version: u32,
    kind: &'static str,
    advisory_only: bool,
    operational_readiness: JsonReadiness,
    repository: JsonRepository<'a>,
    totals: JsonTotals,
    detectors: Vec<JsonDetector<'a>>,
    findings: Vec<JsonFinding<'a>>,
}

#[derive(Serialize)]
pub(super) struct JsonReadiness {
    authoritative: bool,
    affects_readiness: bool,
    operational_blockers: &'static [&'static str],
    command: &'static str,
}

#[derive(Serialize)]
pub(super) struct JsonRepository<'a> {
    path: &'a str,
    source: &'static str,
    tracked_files: usize,
    relevant_files: usize,
    excluded_vendored: usize,
    excluded_generated: usize,
    excluded_non_regular: usize,
}

#[derive(Serialize)]
pub(super) struct JsonTotals {
    findings: usize,
    high: usize,
    medium: usize,
    low: usize,
    rendered: usize,
    omitted: usize,
    full_output: bool,
}

#[derive(Serialize)]
pub(super) struct JsonDetector<'a> {
    name: &'a str,
    description: &'a str,
    status: &'static str,
    applicability_reason: &'a str,
    findings: usize,
    error: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct JsonFinding<'a> {
    detector: &'a str,
    quality_level: &'static str,
    operational_blocker: bool,
    message: &'a str,
    file: &'a str,
    line: Option<i64>,
    evidence: Option<&'a str>,
    suggestion: Option<&'a str>,
}

pub(super) fn format_json(report: &QualityInspection, rendered: &[Finding], full: bool) -> String {
    let json = JsonInspection {
        schema_version: 1,
        kind: "repository_quality",
        advisory_only: true,
        operational_readiness: JsonReadiness {
            authoritative: false,
            affects_readiness: false,
            operational_blockers: &[],
            command: "aethyme broker status readiness",
        },
        repository: JsonRepository {
            path: &report.repository_path,
            source: "tracked_relevant_files",
            tracked_files: report.tracked_file_count,
            relevant_files: report.relevant_file_count,
            excluded_vendored: report.excluded_vendored_count,
            excluded_generated: report.excluded_generated_count,
            excluded_non_regular: report.excluded_non_regular_count,
        },
        totals: JsonTotals {
            findings: report.total_findings,
            high: report.high_count,
            medium: report.medium_count,
            low: report.low_count,
            rendered: rendered.len(),
            omitted: report.total_findings.saturating_sub(rendered.len()),
            full_output: full,
        },
        detectors: report
            .detector_results
            .iter()
            .map(|result| JsonDetector {
                name: &result.detector_name,
                description: &result.description,
                status: if result.applicability.is_applicable() {
                    "executed"
                } else {
                    "skipped"
                },
                applicability_reason: result.applicability.reason(),
                findings: result.findings.len(),
                error: result.error.as_deref(),
            })
            .collect(),
        findings: rendered
            .iter()
            .map(|finding| JsonFinding {
                detector: &finding.detector,
                quality_level: quality_level(finding.severity),
                operational_blocker: false,
                message: &finding.message,
                file: &finding.file_path,
                line: finding.line_number,
                evidence: finding.evidence.as_deref(),
                suggestion: finding.suggestion.as_deref(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&json).expect("quality inspection serializes")
}

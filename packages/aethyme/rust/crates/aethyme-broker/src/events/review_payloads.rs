//! Payloads for graph impact, review lifecycles and quality reports.

use super::*;

pub fn graph_impact_evaluated_payload(report: &crate::GraphImpactReport) -> String {
    json!({
        "schema_version": report.schema_version,
        "revision": report.repository.revision,
        "changed_files": report.request.changed_files,
        "diff_digest": report.request.diff_digest,
        "mode": report.request.mode.as_str(),
        "status": report.status.as_str(),
        "confidence": report.confidence.as_str(),
        "graph_revision": report.provenance.graph_revision,
        "engine_version": report.provenance.engine_version,
        "request_digest": report.provenance.request_digest,
        "result_digest": report.provenance.result_digest,
    })
    .to_string()
}

pub fn review_lifecycle_reassigned_payload(
    lifecycle_id: i64,
    from_session_id: i64,
    to_session_id: i64,
    repository: &str,
    pr_number: i64,
    reason_digest: &str,
) -> String {
    json!({
        "lifecycle_id": lifecycle_id,
        "from_session_id": from_session_id,
        "to_session_id": to_session_id,
        "repository": repository,
        "pr_number": pr_number,
        "reason_digest": reason_digest,
    })
    .to_string()
}

pub fn review_lifecycle_abandoned_payload(
    lifecycle_id: i64,
    repository: &str,
    pr_number: i64,
    reason_digest: &str,
) -> String {
    json!({
        "lifecycle_id": lifecycle_id,
        "repository": repository,
        "pr_number": pr_number,
        "reason_digest": reason_digest,
    })
    .to_string()
}

pub fn quality_report_publication_payload(
    report: &crate::QualityReport,
    outcome: &str,
    operation_id: Option<i64>,
    external_id: Option<&str>,
) -> String {
    json!({
        "schema_version": report.schema_version,
        "repository": report.repository,
        "pull_request": report.pull_request,
        "revision": report.revision,
        "base_revision": report.base_revision,
        "report_digest": report.provenance.report_digest,
        "status": report.status.as_str(),
        "outcome": outcome,
        "operation_id": operation_id,
        "external_id": external_id,
    })
    .to_string()
}

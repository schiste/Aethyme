//! Reading and validating a report document.

use super::*;

pub(super) fn read_report(
    path: &Path,
    relative: &str,
    filed_digests: &BTreeSet<String>,
) -> Result<(ReportSummary, ReportDocument), ReportCaptureError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| ReportCaptureError::Io {
        action: "inspect captured report",
        path: relative.to_string(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ReportCaptureError::InvalidReport {
            path: relative.to_string(),
            reason: "captured report must be a regular file".into(),
        });
    }
    if metadata.len() > REPORT_MAX_BYTES {
        return Err(ReportCaptureError::InvalidReport {
            path: relative.to_string(),
            reason: format!("artifact exceeds {REPORT_MAX_BYTES} bytes"),
        });
    }
    let bytes = std::fs::read(path).map_err(|source| ReportCaptureError::Io {
        action: "read captured report",
        path: relative.to_string(),
        source,
    })?;
    let digest = sha256_hex(&bytes);
    let report = serde_json::from_slice::<ReportDocument>(&bytes).map_err(|_| {
        ReportCaptureError::InvalidReport {
            path: relative.to_string(),
            reason: "invalid report JSON or schema shape".into(),
        }
    })?;
    if report.schema_version != REPORT_DOCUMENT_SCHEMA_VERSION {
        return Err(ReportCaptureError::InvalidReport {
            path: relative.to_string(),
            reason: format!(
                "unsupported report schema {}; expected {}",
                report.schema_version, REPORT_DOCUMENT_SCHEMA_VERSION
            ),
        });
    }
    if report.snapshot.schema_version != REPORT_SNAPSHOT_SCHEMA_VERSION {
        return Err(ReportCaptureError::InvalidReport {
            path: relative.to_string(),
            reason: format!(
                "unsupported snapshot schema {}; expected {}",
                report.snapshot.schema_version, REPORT_SNAPSHOT_SCHEMA_VERSION
            ),
        });
    }
    validate_report_document(&report, relative)?;
    let summary = ReportSummary {
        path: relative.to_string(),
        title: report.title.clone(),
        captured_at: report.captured_at,
        kind: report.kind,
        version: report.snapshot.build.version.clone(),
        report_schema_version: report.schema_version,
        filing_state: if filed_digests.contains(&digest) {
            ReportFilingState::Filed
        } else {
            ReportFilingState::Unfiled
        },
        digest,
    };
    Ok((summary, report))
}

fn validate_report_document(
    report: &ReportDocument,
    relative: &str,
) -> Result<(), ReportCaptureError> {
    let invalid = |reason: String| ReportCaptureError::InvalidReport {
        path: relative.to_string(),
        reason,
    };
    validate_title(&report.title).map_err(|error| invalid(error.to_string()))?;
    if report.captured_at < 0 {
        return Err(invalid("captured_at must be non-negative".into()));
    }
    if report.snapshot.recent_event_types.len() > REPORT_RECENT_EVENT_LIMIT
        || report.snapshot.operations.len() > REPORT_RECENT_OPERATION_LIMIT
        || report.snapshot.gates.len() > REPORT_RECENT_GATE_LIMIT
    {
        return Err(invalid("snapshot exceeds report collection bounds".into()));
    }
    if report
        .snapshot
        .recent_event_types
        .iter()
        .any(|event| !is_safe_event_kind(&event.kind))
    {
        return Err(invalid("snapshot contains an invalid event kind".into()));
    }
    if report
        .snapshot
        .gates
        .iter()
        .filter_map(|gate| gate.triggered_by.as_deref())
        .any(|path| !is_safe_repo_relative(path))
    {
        return Err(invalid(
            "snapshot contains a non-repository-relative trigger path".into(),
        ));
    }
    if report
        .snapshot
        .graph_integrity
        .iter()
        .flat_map(|observation| observation.changed_paths.iter())
        .any(|path| !is_safe_repo_relative(path))
    {
        return Err(invalid(
            "snapshot contains a non-repository-relative graph path".into(),
        ));
    }
    if !report.snapshot.includes_task
        && (report
            .snapshot
            .session
            .as_ref()
            .is_some_and(|session| session.task.is_some())
            || report
                .snapshot
                .operations
                .iter()
                .any(|operation| operation.authorization_reason.is_some()))
    {
        return Err(invalid(
            "snapshot contains task text without includes_task opt-in".into(),
        ));
    }
    Ok(())
}

pub(super) fn report_relative_path(path: &Path) -> String {
    let filename = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    format!(".aethyme/reports/{filename}")
}

pub(super) fn inventory_error_message(error: &ReportCaptureError) -> String {
    match error {
        ReportCaptureError::InvalidReport { reason, .. } => reason.clone(),
        other => other.to_string(),
    }
}

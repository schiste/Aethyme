//! Listing and showing captured reports.

use super::*;

/// List captured reports without mutating report bytes, filing state, or
/// broker telemetry. Invalid artifacts are reported alongside valid ones.
pub fn list_reports(main_root: &Path) -> Result<ReportList, ReportCaptureError> {
    let reports_root = main_root.join(".aethyme/reports");
    ensure_safe_reports_directory(&reports_root)?;
    if !reports_root.exists() {
        return Ok(ReportList {
            schema_version: REPORT_INVENTORY_SCHEMA_VERSION,
            reports: Vec::new(),
            invalid: Vec::new(),
        });
    }
    let filed_digests = load_filed_digests(&reports_root)?;
    let entries = std::fs::read_dir(&reports_root).map_err(|source| ReportCaptureError::Io {
        action: "read report directory",
        path: ".aethyme/reports".into(),
        source,
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ReportCaptureError::Io {
            action: "read report directory entry",
            path: ".aethyme/reports".into(),
            source,
        })?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name != REPORT_FILINGS_FILENAME
                    && !name.starts_with(".report-")
                    && !name.ends_with(".issue.json")
                    && !name.ends_with(".issue.md")
            })
        {
            paths.push(path);
        }
    }
    paths.sort_by(|left, right| left.file_name().cmp(&right.file_name()));

    let mut reports = Vec::new();
    let mut invalid = Vec::new();
    for path in paths {
        let relative = report_relative_path(&path);
        match read_report(&path, &relative, &filed_digests) {
            Ok((summary, _)) => reports.push(summary),
            Err(error) => invalid.push(InvalidReportEntry {
                path: relative,
                error: inventory_error_message(&error),
            }),
        }
    }
    reports.sort_by(|left, right| {
        right
            .captured_at
            .cmp(&left.captured_at)
            .then_with(|| left.path.cmp(&right.path))
    });
    invalid.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(ReportList {
        schema_version: REPORT_INVENTORY_SCHEMA_VERSION,
        reports,
        invalid,
    })
}

/// Inspect one captured report selected by filename or its canonical
/// repository-relative report path.
pub fn show_report(
    main_root: &Path,
    requested: &Path,
) -> Result<ReportInspection, ReportCaptureError> {
    let reports_root = main_root.join(".aethyme/reports");
    ensure_safe_reports_directory(&reports_root)?;
    let filename = report_filename(requested)?;
    let relative = format!(".aethyme/reports/{filename}");
    let path = reports_root.join(filename);
    if !path.exists() {
        return Err(ReportCaptureError::ReportNotFound(relative));
    }
    let filed_digests = load_filed_digests(&reports_root)?;
    let (summary, report) = read_report(&path, &relative, &filed_digests)?;
    Ok(ReportInspection {
        schema_version: REPORT_INVENTORY_SCHEMA_VERSION,
        summary,
        report,
    })
}

pub(crate) fn ensure_safe_reports_directory(reports_root: &Path) -> Result<(), ReportCaptureError> {
    if std::fs::symlink_metadata(reports_root)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(ReportCaptureError::SymlinkedReportDirectory(
            ".aethyme/reports".into(),
        ));
    }
    Ok(())
}

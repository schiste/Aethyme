//! Writing the rendered form for review.

use super::*;

/// Atomically write a human-editable reviewed-issue artifact. Metadata stays
/// in a hidden comment while the visible bytes are ordinary Markdown.
pub fn write_issue_form_render_atomic(
    main_root: &Path,
    requested: &Path,
    rendered: &IssueFormRenderResult,
) -> Result<IssueFormWriteResult, ReportCaptureError> {
    let filename = reviewed_issue_filename(requested)?;
    let reports_root = main_root.join(".aethyme/reports");
    if std::fs::symlink_metadata(&reports_root)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(ReportCaptureError::SymlinkedReportDirectory(
            ".aethyme/reports".into(),
        ));
    }
    std::fs::create_dir_all(&reports_root).map_err(|source| ReportCaptureError::Io {
        action: "create report directory",
        path: ".aethyme/reports".into(),
        source,
    })?;
    let metadata = IssueReviewArtifactMetadata {
        schema_version: ISSUE_REVIEW_ARTIFACT_SCHEMA_VERSION,
        issue_title: rendered.issue_title.clone(),
        report_digest: rendered.report_digest.clone(),
        form_path: rendered.form_path.clone(),
        fields: rendered.fields.clone(),
    };
    let metadata = serde_json::to_string(&metadata)?;
    let bytes = format!(
        "<!-- {ISSUE_REVIEW_ARTIFACT_MARKER}\n{metadata}\n-->\n{}",
        rendered.markdown
    )
    .into_bytes();
    let digest = crate::report::sha256_hex(&bytes);
    let relative = format!(".aethyme/reports/{filename}");
    let destination = reports_root.join(filename);
    let mut temporary = tempfile::Builder::new()
        .prefix(".report-render-")
        .tempfile_in(&reports_root)
        .map_err(|source| ReportCaptureError::Io {
            action: "create temporary reviewed report",
            path: ".aethyme/reports".into(),
            source,
        })?;
    temporary
        .write_all(&bytes)
        .and_then(|()| temporary.flush())
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|source| ReportCaptureError::Io {
            action: "write temporary reviewed report",
            path: ".aethyme/reports/<temporary>".into(),
            source,
        })?;
    temporary
        .persist_noclobber(&destination)
        .map_err(|error| match error.error.kind() {
            std::io::ErrorKind::AlreadyExists => {
                ReportCaptureError::DestinationExists(relative.clone())
            }
            _ => ReportCaptureError::Io {
                action: "publish reviewed report",
                path: relative.clone(),
                source: error.error,
            },
        })?;
    std::fs::File::open(&reports_root)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| ReportCaptureError::Io {
            action: "sync report directory",
            path: ".aethyme/reports".into(),
            source,
        })?;
    Ok(IssueFormWriteResult {
        path: relative,
        sha256: digest,
        bytes: bytes.len(),
        valid: rendered.valid,
        missing_required: rendered.missing_required.clone(),
    })
}

fn reviewed_issue_filename(requested: &Path) -> Result<&str, ReportCaptureError> {
    let components = requested.components().collect::<Vec<_>>();
    let filename = match components.as_slice() {
        [Component::Normal(filename)] => filename.to_str(),
        [
            Component::Normal(aethyme),
            Component::Normal(reports),
            Component::Normal(filename),
        ] if *aethyme == ".aethyme" && *reports == "reports" => filename.to_str(),
        _ => None,
    }
    .filter(|name| name.ends_with(".issue.md") && !name.starts_with(".report-"))
    .ok_or_else(|| ReportCaptureError::InvalidOutput(requested.display().to_string()))?;
    Ok(filename)
}

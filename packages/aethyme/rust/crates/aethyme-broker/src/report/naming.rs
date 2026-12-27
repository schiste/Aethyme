//! Titles, file names and digests.

use super::*;

pub(super) fn validate_title(title: &str) -> Result<(), ReportCaptureError> {
    if title.trim().is_empty() {
        return Err(ReportCaptureError::InvalidTitle(
            "title must not be empty".into(),
        ));
    }
    if title.chars().any(char::is_control) {
        return Err(ReportCaptureError::InvalidTitle(
            "title must be a single line without control characters".into(),
        ));
    }
    Ok(())
}

pub(super) fn report_filename(path: &Path) -> Result<String, ReportCaptureError> {
    let parts = path.components().collect::<Vec<_>>();
    let name = match parts.as_slice() {
        [Component::Normal(name)] => Some(name),
        [
            Component::Normal(aethyme),
            Component::Normal(reports),
            Component::Normal(name),
        ] if *aethyme == ".aethyme" && *reports == "reports" => Some(name),
        _ => None,
    };
    let Some(name) = name.and_then(|name| name.to_str()) else {
        return Err(ReportCaptureError::InvalidOutput(
            path.to_string_lossy().into_owned(),
        ));
    };
    if name.is_empty()
        || name == "."
        || name == ".."
        || name == REPORT_FILINGS_FILENAME
        || name.starts_with(".report-")
        || name.ends_with(".issue.json")
        || name.ends_with(".issue.md")
    {
        return Err(ReportCaptureError::InvalidOutput(
            path.to_string_lossy().into_owned(),
        ));
    }
    Ok(name.to_string())
}

pub(super) fn sync_directory(path: &Path) -> Result<(), ReportCaptureError> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| ReportCaptureError::Io {
            action: "sync report directory",
            path: ".aethyme/reports".into(),
            source,
        })
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

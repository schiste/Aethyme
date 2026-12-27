//! Reading the reviewed report.

use super::*;

pub(super) fn validate_confirmation(value: &str) -> Result<(), ReportFileError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ReportFileError::InvalidConfirmation(value.into()));
    }
    Ok(())
}

pub(super) fn reviewed_report_path(
    reports_root: &Path,
    requested: &Path,
) -> Result<(std::path::PathBuf, String), ReportFileError> {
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
    .filter(|name| {
        (name.ends_with(".issue.md") || name.ends_with(".issue.json"))
            && !name.starts_with(".report-")
    })
    .ok_or_else(|| ReportFileError::InvalidPath(requested.display().to_string()))?;
    let relative = format!(".aethyme/reports/{filename}");
    Ok((reports_root.join(filename), relative))
}

pub(super) fn read_reviewed_report(
    path: &Path,
    relative: &str,
) -> Result<Vec<u8>, ReportFileError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            ReportFileError::NotFound(relative.into())
        } else {
            ReportFileError::Io {
                action: "inspect reviewed report",
                path: relative.into(),
                source,
            }
        }
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ReportFileError::InvalidArtifact {
            path: relative.into(),
            reason: "reviewed report must be a regular file".into(),
        });
    }
    if metadata.len() > REPORT_MAX_BYTES {
        return Err(ReportFileError::InvalidArtifact {
            path: relative.into(),
            reason: format!("artifact exceeds {REPORT_MAX_BYTES} bytes"),
        });
    }
    std::fs::read(path).map_err(|source| ReportFileError::Io {
        action: "read reviewed report",
        path: relative.into(),
        source,
    })
}

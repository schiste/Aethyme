//! Reading the repository's issue form.

use super::*;

pub(super) fn read_issue_form(
    main_root: &Path,
    requested: &Path,
) -> Result<(String, IssueForm), ReportCaptureError> {
    let filename = issue_form_filename(requested)?;
    let relative = format!("{ISSUE_FORM_DIRECTORY}/{filename}");
    let github = main_root.join(".github");
    let forms_root = github.join("ISSUE_TEMPLATE");
    let path = forms_root.join(filename);
    for candidate in [&github, &forms_root, &path] {
        if std::fs::symlink_metadata(candidate)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(ReportCaptureError::SymlinkedIssueFormPath(relative));
        }
    }
    let metadata = std::fs::metadata(&path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            ReportCaptureError::IssueFormNotFound(relative.clone())
        } else {
            ReportCaptureError::Io {
                action: "inspect issue form",
                path: relative.clone(),
                source,
            }
        }
    })?;
    if !metadata.is_file() {
        return Err(ReportCaptureError::InvalidIssueForm {
            path: relative,
            reason: "not a regular file".into(),
        });
    }
    if metadata.len() > ISSUE_FORM_MAX_BYTES {
        return Err(ReportCaptureError::InvalidIssueForm {
            path: relative,
            reason: format!("file exceeds {ISSUE_FORM_MAX_BYTES} bytes"),
        });
    }
    let source = std::fs::read_to_string(&path).map_err(|source| ReportCaptureError::Io {
        action: "read issue form",
        path: relative.clone(),
        source,
    })?;
    let form = noyalib::from_str::<IssueForm>(&source).map_err(|error| {
        ReportCaptureError::InvalidIssueForm {
            path: relative.clone(),
            reason: error.to_string(),
        }
    })?;
    if form.name.trim().is_empty() {
        return Err(ReportCaptureError::InvalidIssueForm {
            path: relative,
            reason: "name must not be empty".into(),
        });
    }
    Ok((relative, form))
}

pub(super) fn issue_form_filename(requested: &Path) -> Result<&str, ReportCaptureError> {
    let components = requested.components().collect::<Vec<_>>();
    let filename = match components.as_slice() {
        [Component::Normal(filename)] => filename.to_str(),
        [
            Component::Normal(github),
            Component::Normal(directory),
            Component::Normal(filename),
        ] if *github == ".github" && *directory == "ISSUE_TEMPLATE" => filename.to_str(),
        _ => None,
    }
    .filter(|name| !name.is_empty() && Path::new(name).extension().is_some_and(|ext| ext == "yml"))
    .ok_or_else(|| ReportCaptureError::InvalidIssueFormPath(requested.display().to_string()))?;
    Ok(filename)
}

pub(super) fn field_kind(value: &str) -> IssueFormFieldKind {
    match value {
        "input" => IssueFormFieldKind::Input,
        "textarea" => IssueFormFieldKind::Textarea,
        "dropdown" => IssueFormFieldKind::Dropdown,
        "checkboxes" => IssueFormFieldKind::Checkboxes,
        "markdown" => IssueFormFieldKind::Markdown,
        _ => IssueFormFieldKind::Unknown,
    }
}

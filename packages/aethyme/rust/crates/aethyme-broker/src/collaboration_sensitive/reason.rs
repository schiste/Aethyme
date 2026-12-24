//! Reason codes and lock paths.

use super::*;

impl ReasonCode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::SuspectedTestSecretExposure => "suspected_test_secret_exposure",
            Self::MisroutedContext => "misrouted_context",
            Self::OperatorRequestedPurge => "operator_requested_purge",
        }
    }
}

pub(super) fn lock_path_for_project_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("spool/sensitive-response.lock")
}

pub(super) fn lock_path(store: &CollaborationStore) -> PathBuf {
    lock_path_for_project_dir(store.project_dir())
}

pub(super) fn marker_path_for_project_dir(project_dir: &Path) -> Result<PathBuf, SensitiveError> {
    let parent = project_dir
        .parent()
        .ok_or_else(|| SensitiveError::Invalid("project directory has no parent".into()))?;
    let name = project_dir
        .file_name()
        .ok_or_else(|| SensitiveError::Invalid("project key is missing".into()))?;
    Ok(parent.join(".local-authority").join(name).join(MARKER_NAME))
}

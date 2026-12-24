//! The apply operations other modules call.

use super::*;

#[allow(dead_code)]
pub fn apply(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    confirmation: &str,
) -> Result<RepositoryUpgradePlan, String> {
    apply_with_resolution_file(repo_hint, requested_mode, confirmation, None)
}

pub fn apply_initial_enrollment(
    repo_hint: &Path,
    enrollment_session_id: i64,
    confirmation: &str,
) -> Result<RepositoryUpgradePlan, String> {
    apply_with_resolution_file_excluding_session(
        repo_hint,
        Some(RepositoryMode::Canonical),
        confirmation,
        None,
        Some(enrollment_session_id),
    )
}

pub(super) fn refuse_unjournaled_in_progress_marker(
    repo: &Path,
    requested_mode: Option<RepositoryMode>,
) -> Result<(), String> {
    let Some(mode) = requested_mode.or_else(|| detect_mode(repo)) else {
        return Ok(());
    };
    if read_marker(repo, mode)?
        .as_ref()
        .is_some_and(marker_upgrade_is_in_progress)
    {
        return Err(format!(
            "{} records an interrupted legacy upgrade; an in-progress marker never authorizes retry, and no rollback journal can be inferred — restore the repository from reviewed Git state before creating a new plan",
            mode.marker_path()
        ));
    }
    Ok(())
}

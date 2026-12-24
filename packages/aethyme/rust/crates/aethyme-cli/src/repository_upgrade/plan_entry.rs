//! The plan operations other modules call.

use super::*;

#[allow(dead_code)]
pub fn plan(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
) -> Result<RepositoryUpgradePlan, String> {
    build_plan(
        repo_hint,
        requested_mode,
        None,
        None,
        RepositoryPlanIntent::SchemaUpgrade,
    )
    .map(|built| built.report)
}

/// Build the exact tracked tree for first canonical enrollment. The optional
/// session is the isolated enrollment worker itself; excluding it prevents
/// that worker from making its own reviewed migration appear unsafe.
pub fn initial_enrollment_plan(
    repo_hint: &Path,
    enrollment_session_id: Option<i64>,
) -> Result<RepositoryUpgradePlan, String> {
    initial_enrollment_plan_with_diff(repo_hint, enrollment_session_id).map(|(report, _)| report)
}

/// Build the first-enrollment report and its exact generated-content diff from
/// the same disposable proposal. Full diff text stays outside the report; the
/// existing diff hash remains the plan-binding value.
pub(crate) fn initial_enrollment_plan_with_diff(
    repo_hint: &Path,
    enrollment_session_id: Option<i64>,
) -> Result<(RepositoryUpgradePlan, String), String> {
    let built = build_plan(
        repo_hint,
        Some(RepositoryMode::Canonical),
        None,
        enrollment_session_id,
        RepositoryPlanIntent::SchemaUpgrade,
    )?;
    Ok((built.report, built.migration_diff))
}

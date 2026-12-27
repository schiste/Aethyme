//! Reconciling a failed create.

use super::*;

/// Decide whether a failed `gh` create nevertheless created something.
///
/// The same shape as [`reconcile_failed_push`]: observe external state, then
/// classify, and record what was observed. Two independent kinds of evidence
/// answer it and the stronger one wins. `gh` prints the new resource's URL once
/// the API call has returned, so a URL on stdout is proof even when the process
/// then exits non-zero. When stdout is silent the repository itself is asked,
/// and the watermark taken before the run is what separates what this run
/// created from what was already there.
///
/// Every path that cannot see far enough records a named reason and stays
/// unknown rather than guessing, because it is a wrong "failed" that makes a
/// blind retry look safe (#184).
#[cfg(test)]
pub(super) fn reconcile_failed_github_create(
    cwd: &Path,
    repository: &str,
    planning: &CreatePlanning,
    stdout: &[u8],
) -> Option<(OperationStatus, serde_json::Value)> {
    reconcile_failed_github_create_with_deadline(
        cwd,
        repository,
        planning,
        stdout,
        false,
        AdmissionDeadline::start(QueueWait::Forever),
    )
    .ok()
    .flatten()
}

pub(super) fn reconcile_failed_github_create_with_deadline(
    cwd: &Path,
    repository: &str,
    planning: &CreatePlanning,
    stdout: &[u8],
    stdout_truncated: bool,
    deadline: AdmissionDeadline,
) -> Result<Option<(OperationStatus, serde_json::Value)>, BrokerOpError> {
    let CreatePlanning::Planned(plan) = planning else {
        return Ok(planning.journal_value().map(|mut value| {
            value["evidence"] = json!({
                "classification": "unknown",
                "reason": "create_plan_unavailable",
            });
            (OperationStatus::OutcomeUnknown, value)
        }));
    };
    let mut value = planning.journal_value().expect("planned create");
    if let Some(created) = created_resource_url_if_complete(
        &String::from_utf8_lossy(stdout),
        repository,
        stdout_truncated,
    ) {
        value["evidence"] = json!({
            "classification": "succeeded",
            "source": "command_output",
            "created": created,
        });
        return Ok(Some((OperationStatus::Succeeded, value)));
    }
    let Some(watermark) = plan.watermark else {
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "pre_create_number_watermark_unavailable",
        });
        return Ok(Some((OperationStatus::OutcomeUnknown, value)));
    };
    let Some(listed) = github_list_within(
        &plan.collection,
        repository,
        &["number", "url", plan.identity_field.as_str()],
        CREATE_OBSERVATION_LIMIT,
        cwd,
        deadline,
        "observing GitHub create after failure",
    )?
    else {
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "post_create_repository_evidence_unavailable",
        });
        return Ok(Some((OperationStatus::OutcomeUnknown, value)));
    };
    let (status, evidence) = classify_create_observation(plan, watermark, &listed);
    value["evidence"] = evidence;
    Ok(Some((status, value)))
}

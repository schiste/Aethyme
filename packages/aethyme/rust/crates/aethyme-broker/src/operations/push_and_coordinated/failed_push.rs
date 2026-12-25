//! Reconciling a failed push.

use super::*;

pub(super) fn reconcile_failed_push(
    cwd: &Path,
    planning: &PushPlanning,
    remote_contact: Option<RemoteContactEvidence>,
) -> Option<(OperationStatus, serde_json::Value)> {
    let PushPlanning::Planned(plan) = planning else {
        return planning.journal_value().map(|mut value| {
            value["evidence"] = json!({
                "classification": "unknown",
                "reason": "exact_push_plan_unavailable",
            });
            (OperationStatus::OutcomeUnknown, value)
        });
    };
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        let mut value = planning.journal_value().expect("planned push");
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "local_repository_evidence_unavailable",
        });
        return Some((OperationStatus::OutcomeUnknown, value));
    };
    let destination_refs = plan
        .destinations
        .iter()
        .map(|destination| destination.destination_ref.clone())
        .collect::<Vec<_>>();
    let Ok(observed) = repo.remote_ref_oids(&plan.remote, &destination_refs) else {
        let mut value = planning.journal_value().expect("planned push");
        value["evidence"] = json!({
            "classification": "unknown",
            "reason": "post_push_remote_evidence_unavailable",
        });
        return Some((OperationStatus::OutcomeUnknown, value));
    };

    let observation = classify_exact_push_observation(plan, &observed);
    let status = match observation.outcome {
        Some("succeeded") => OperationStatus::Succeeded,
        Some("failed") => OperationStatus::Failed,
        _ => OperationStatus::OutcomeUnknown,
    };
    let mut value = planning.journal_value().expect("planned push");
    value["evidence"] = json!({
        "classification": observation.classification,
        "destinations": observation.destinations,
    });
    if let Some(remote_contact) = remote_contact {
        value["evidence"]["remote_contact"] = json!(remote_contact.remote_contact);
        value["evidence"]["remote_write_contact"] = json!(remote_contact.remote_write_contact);
        value["evidence"]["remote_not_contacted"] = json!(remote_contact.remote_not_contacted);
    }
    Some((status, value))
}

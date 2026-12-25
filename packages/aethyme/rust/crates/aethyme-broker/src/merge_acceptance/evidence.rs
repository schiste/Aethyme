//! Checking the gate and review evidence of a submission.

use super::*;

pub(super) fn verify_gates(
    required: &BTreeSet<String>,
    entry: Option<&MergeQueueEntry>,
    head: &str,
    base: &str,
    tree: &str,
) -> Result<(), String> {
    let entry = entry
        .filter(|entry| {
            entry.status == MergeStatus::Verified
                && entry.head_commit == head
                && entry.merged_tree.as_deref() == Some(tree)
        })
        .ok_or("no verified submission for this session and exact candidate; run broker submit")?;
    let details: SubmissionDetails =
        serde_json::from_str(entry.details_json.as_deref().unwrap_or(""))
            .map_err(|_| "submission has no readable gate evidence; run broker submit")?;
    if details.base != base {
        return Err("submission was verified against a different base; run broker submit".into());
    }
    for name in required {
        if !details.gates.iter().any(|gate| {
            gate.gate == *name && gate.status == GateStatus::Pass && gate.tree_hash == tree
        }) {
            return Err(format!(
                "required gate {name:?} has no pass for the candidate tree"
            ));
        }
    }
    Ok(())
}

pub(super) fn verify_reviews(
    required: &BTreeSet<String>,
    rows: &[ReviewRequest],
    trigger: &ReviewTriggerPolicy,
    head: &str,
    base: &str,
) -> Result<(), String> {
    for name in required {
        let require_base = trigger.schedule_for(name).freshness == ReviewFreshness::HeadAndBase;
        let latest = rows
            .iter()
            .filter(|row| {
                row.review_type == *name
                    && row.head_commit == head
                    && (!require_base || row.base_commit.as_deref() == Some(base))
            })
            .max_by_key(|row| (row.updated_at, row.id));
        if !latest.is_some_and(|row| {
            row.state == ReviewRequestState::Satisfied
                && row.completed_for_commit.as_deref() == Some(head)
                && row.verdict == Some(ReviewVerdict::Pass)
                && row.reviewer.is_some()
        }) {
            return Err(format!(
                "required review {name:?} has no passing completion for the required revision"
            ));
        }
    }
    Ok(())
}

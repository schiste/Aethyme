//! The coordinated GitHub writes, and the observation that closes a tick.

use super::*;

/// The writes made, and the failure that stopped them.
pub(super) fn perform_writes(
    broker: &mut Broker,
    session_id: Option<i64>,
    target: &Target<'_>,
    plan: &crate::ReviewExecutionPlan,
    rows_by_type: &std::collections::BTreeMap<String, i64>,
) -> Result<(Vec<serde_json::Value>, Option<String>), UsageError> {
    // Every GitHub write goes through the coordinated lane, which takes the
    // repository write lock and records the operation. A failed call stops the
    // tick: the rest of the projection describes a pull request state this one
    // was supposed to establish.
    //
    // Before it stops, the review that call was asking for goes back to
    // `abandoned`. The ledger's unique index makes a row permanent for its
    // head, so leaving it at `requested` would mean one failed `gh` call
    // settles that dimension forever -- the next tick would read the row,
    // count it as spend, and skip. `abandoned` is the one state the router may
    // ask about again, which is what turns a transient GitHub failure into a
    // retry instead of a silently missing review.
    let mut performed = Vec::new();
    for call in &plan.gh {
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id: session_id.expect("a non-dry run requires a session"),
                provider: crate::OperationProvider::Github,
                repository: Some(target.repository.to_string()),
                resolved_target: None,
                scope: Some(format!("pr/{}", target.pull_request)),
                declared_effect: Some(if call.destructive {
                    crate::OperationEffect::Destructive
                } else {
                    crate::OperationEffect::Write
                }),
                destructive_confirmed: call.destructive,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(call.purpose.clone()),
                args: call.args.clone(),
            })
            .map_err(to_usage)?;
        // What the provider said, classified. Built for every call because the
        // failing branch below needs it in two places and the report needs it
        // whether or not a review row is attached to this call.
        let refusal = if report.stdout_truncated || report.stderr_truncated {
            crate::ReviewRefusal::from_provider_output(
                "",
                "",
                "provider output was truncated; refusal evidence is incomplete",
            )
        } else {
            crate::ReviewRefusal::from_provider_output(
                &report.stdout,
                &report.stderr,
                &format!("the coordinated GitHub write failed: {}", call.purpose),
            )
        };
        performed.push(serde_json::json!({
            "purpose": call.purpose,
            "operation_id": report.operation.id,
            "success": report.command_success,
            // Why it failed, in the provider's own words and as a class. #173:
            // this was dropped, so a spent quota reached the operator as a row
            // indistinguishable from "not requested yet".
            "refusal": (!report.command_success).then(|| refusal.clone()),
        }));
        if !report.command_success {
            if let Some(id) = call
                .review_type
                .as_deref()
                .and_then(|review_type| rows_by_type.get(review_type))
            {
                broker
                    .store()
                    .set_review_request_state(
                        *id,
                        crate::ReviewRequestState::Abandoned,
                        // The classification and the provider's words, not the
                        // fact that something failed -- which the state
                        // already said. `abandoned` is where a refused review
                        // lands, and until now the row could not say whether
                        // waiting would help (#173).
                        Some(&refusal.detail()),
                        now_ms(),
                    )
                    .map_err(to_usage)?;
            }
            // The classification rides on the error too. A caller that only
            // reads exit status and stderr is the common case, and it is the
            // one that spent 48 hours not knowing in #173.
            return Ok((
                performed,
                Some(format!(
                    "coordinated GitHub write failed: {} [{}]",
                    call.purpose,
                    refusal.detail()
                )),
            ));
        }
    }
    Ok((performed, None))
}

pub(super) fn record_observation(
    broker: &mut Broker,
    target: &Target<'_>,
    snapshot: Option<&crate::ProviderPullRequest>,
    eligible: &[crate::EligibleReview],
    rule_actions: &crate::RuleActions,
    rule_comments: &crate::RuleCommentPlan,
) -> Result<(), UsageError> {
    // The tick acted, so this look becomes the one the next tick compares
    // against. Deliberately last: recording it earlier would mean a tick that
    // failed part-way had already declared the transition handled, and the
    // next tick would see `Scheduled` and never retry what it missed. A tick
    // that postponed something for want of the provenance has not handled the
    // transition either.
    if let Some(snapshot) = snapshot
        .filter(|snapshot| !waits_for_provenance(snapshot, eligible, rule_actions, rule_comments))
    {
        broker
            .store()
            .record_pull_request_observation(&crate::PullRequestObservation {
                repository: target.repository.to_string(),
                pr_number: target.pull_request,
                head_commit: snapshot.head_commit.clone(),
                base_ref: snapshot.base_ref.clone(),
                base_commit: snapshot.base_commit.clone(),
                is_draft: snapshot.is_draft,
                state: snapshot.state.clone(),
                dismissed_reviews: snapshot.dismissed_reviews,
                observed_at: now_ms(),
            })
            .map_err(to_usage)?;
    }

    Ok(())
}

//! Rule comments, appended to the plan's GitHub writes.

use super::*;

pub(super) fn add_rule_comments(
    plan: &mut crate::ReviewExecutionPlan,
    policies: &Policies,
    target: &Target<'_>,
    (facts, pr_facts): (&crate::ChangeFacts, &crate::PrProjectionFacts),
    snapshot: Option<&crate::ProviderPullRequest>,
    base: &str,
) -> crate::RuleCommentPlan {
    let rule_comments = plan_rule_comments_for(
        &policies.trigger,
        &policies.projection,
        facts,
        pr_facts,
        &crate::RuleCommentContext {
            pull_request: target.pull_request,
            head: target.head.to_string(),
            base: snapshot
                .map(|snapshot| snapshot.base_ref.clone())
                .filter(|base_ref| !base_ref.is_empty())
                .unwrap_or_else(|| base.to_string()),
        },
    );
    // After the projection, so the review record is current before a rule's
    // comment points at it.
    for action in &rule_comments.actions {
        plan.gh.push(crate::GhCall {
            review_type: None,
            purpose: action.reason(target.pull_request),
            args: action.gh_args(target.repository, target.pull_request),
            destructive: matches!(action, crate::RuleCommentAction::Delete { .. }),
        });
    }
    rule_comments
}

pub(super) fn with_rule_comments(
    mut report: serde_json::Value,
    rule_comments: &crate::RuleCommentPlan,
) -> serde_json::Value {
    report["rule_comments"] = serde_json::json!(rule_comments.decisions);
    report
}

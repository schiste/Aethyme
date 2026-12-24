//! Parsing delivery policies and event kinds.

use super::*;

pub(in super::super) fn parse_delivery_policy(
    value: Option<&str>,
) -> Result<crate::DeliveryPolicy, UsageError> {
    match value.unwrap_or("notify") {
        "notify" => Ok(crate::DeliveryPolicy::Notify),
        "resume" => Ok(crate::DeliveryPolicy::Resume),
        "review-and-push" | "review_and_push" => Ok(crate::DeliveryPolicy::ReviewAndPush),
        value => Err(UsageError::Message(format!(
            "unknown delivery policy {value:?}; expected notify, resume, or review-and-push"
        ))),
    }
}

pub(in super::super) fn parse_pull_request_event_kinds(
    value: Option<&str>,
) -> Result<Vec<crate::PullRequestActivityKind>, UsageError> {
    let value = value.unwrap_or("comments,reviews,checks");
    let mut kinds = Vec::new();
    for item in value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let kind = match item {
            "comment" | "comments" => crate::PullRequestActivityKind::Comment,
            "review" | "reviews" => crate::PullRequestActivityKind::Review,
            "check" | "checks" => crate::PullRequestActivityKind::Check,
            _ => {
                return Err(UsageError::Message(format!(
                    "unknown pull request event kind {item:?}; expected comments, reviews, or checks"
                )));
            }
        };
        kinds.push(kind);
    }
    if kinds.is_empty() {
        return Err(UsageError::Message(
            "--events must select comments, reviews, or checks".into(),
        ));
    }
    kinds.sort();
    kinds.dedup();
    Ok(kinds)
}

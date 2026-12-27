//! The broker's own comments and labels on a pull request.

use super::*;

/// Aethyme's own comment on a pull request, from the `comments` array of
/// `gh pr view --json comments`.
///
/// The id is read from each comment's `url` and never from its `id`: `gh`
/// reports the latter as a GraphQL node id, while the endpoint that edits a
/// comment takes the REST integer. See [`crate::rest_comment_id`].
///
/// A comment whose url yields no id is skipped when it is someone else's --
/// it was never a candidate, so nothing is lost -- and is an error when it
/// carries [`crate::COMMENT_MARKER`]. That asymmetry is the whole point of
/// this function. Elsewhere in `read_pull_request_facts`, missing data means
/// the pull request really might be untouched, and planning to create is the
/// right guess. Here the pull request demonstrably is not untouched: Aethyme's
/// own comment is sitting in the payload. Reporting it absent is not a guess
/// but a known-false statement, and the write it licenses posts a second
/// comment beside the first. Refusing costs one sweep; guessing costs a comment
/// per sweep, forever, and the duplicates cannot be told apart afterwards.
pub(in super::super) fn owned_comment_from_view(
    repository: &str,
    pull_request: i64,
    comments: &[serde_json::Value],
) -> Result<Option<crate::OwnedComment>, UsageError> {
    let mut readable: Vec<(i64, String)> = Vec::new();
    for comment in comments {
        let Some(body) = comment["body"].as_str() else {
            continue;
        };
        match comment["url"].as_str().and_then(crate::rest_comment_id) {
            Some(id) => readable.push((id, body.to_string())),
            None if body.contains(crate::COMMENT_MARKER) => {
                return Err(UsageError::Message(format!(
                    "{repository}#{pull_request} already carries an Aethyme review comment, but \
                     its REST id could not be read from its url ({}); refusing to project rather \
                     than post a second comment beside it. `gh pr view --json comments` must \
                     report a url ending in `#issuecomment-<id>`.",
                    comment["url"].as_str().unwrap_or("<no url>")
                )));
            }
            None => {}
        }
    }
    Ok(crate::find_owned_comment(
        readable.iter().map(|(id, body)| (*id, body.as_str())),
    ))
}

/// The broker's own rule comments (#596), by key, or `None` when they cannot
/// be read safely.
///
/// "Own" means written by the identity `gh` acts as. Anybody can paste a
/// marker into a comment; adopting one would let a rule edit or delete it.
/// Without that identity, or with a marked comment whose REST id is
/// unreadable, the answer is `None` and no rule comment is written.
pub(super) fn rule_comments_from_view(
    viewer: Option<std::process::Output>,
    comments: &[serde_json::Value],
) -> Option<std::collections::BTreeMap<String, crate::OwnedComment>> {
    let viewer = viewer
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|login| !login.is_empty() && login != "null")?;
    let mut readable: Vec<(i64, String, String)> = Vec::new();
    for comment in comments {
        let Some(body) = comment["body"].as_str() else {
            continue;
        };
        let author = comment["author"]["login"].as_str().unwrap_or_default();
        match comment["url"].as_str().and_then(crate::rest_comment_id) {
            Some(id) => readable.push((id, author.to_string(), body.to_string())),
            None if author == viewer && crate::rule_comments::rule_comment_key(body).is_some() => {
                return None;
            }
            None => {}
        }
    }
    Some(crate::own_rule_comments(
        readable
            .iter()
            .map(|(id, author, body)| (*id, author.as_str(), body.as_str())),
        &viewer,
    ))
}

/// The first `[review.projection] reserved` label the pull request carries.
///
/// Only the human skip-review set counts: the boundary exemption labels are
/// protected from removal but must not silence rule comments.
pub(super) fn carried_reserved_label(
    projection: &crate::PrProjectionPolicy,
    current_labels: &[String],
) -> Option<String> {
    projection
        .reserved
        .iter()
        .map(|suffix| format!("{}{suffix}", projection.label_prefix))
        .find(|label| current_labels.contains(label))
}

/// What a pull request's rule comments should become (#596).
///
/// Suppressed for a fork's pull request unless the trigger includes forks,
/// when the fork status itself is unknown, and when the pull request carries
/// a reserved label such as `aethyme/skip-review`: a judgement parked there by
/// a human is not something a rule talks over.
pub(super) fn plan_rule_comments_for(
    trigger: &crate::ReviewTriggerPolicy,
    projection: &crate::PrProjectionPolicy,
    facts: &crate::ChangeFacts,
    pr_facts: &crate::PrProjectionFacts,
    context: &crate::RuleCommentContext,
) -> crate::RuleCommentPlan {
    let wants = crate::rule_comment_wants(trigger, facts, context);
    let reserved = carried_reserved_label(projection, &pr_facts.current_labels);
    let suppressed = if facts.from_fork.is_none() {
        Some("whether the pull request comes from a fork could not be read".to_string())
    } else if facts.from_fork == Some(true) && !trigger.include_forks {
        Some(
            "pull request is from a fork; rule comments are not posted on forks unless \
             `[review.trigger] include_forks = true`"
                .to_string(),
        )
    } else {
        reserved.map(|label| format!("the pull request carries the reserved label `{label}`"))
    };
    crate::plan_rule_comments(
        &wants,
        pr_facts.rule_comments.as_ref(),
        suppressed.as_deref(),
    )
}

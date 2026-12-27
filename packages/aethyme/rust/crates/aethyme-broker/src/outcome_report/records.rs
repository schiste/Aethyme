//! Recording the actions a report took.

use super::*;

pub(super) fn owners_section(owners: &[CommitOwner], unowned: usize) -> String {
    if owners.is_empty() && unowned == 0 {
        return String::new();
    }
    let mut section = String::from("\n\n### Who to ask\n");
    for owner in owners {
        let pull_request = owner
            .pull_request
            .map(|number| format!(", #{number}"))
            .unwrap_or_default();
        let state = if owner.live {
            "live, notified"
        } else {
            "ended"
        };
        section.push_str(&format!(
            "- session {} (`{}`{pull_request}): {state}\n",
            owner.session_id, owner.branch
        ));
    }
    if unowned > 0 {
        section.push_str(&format!("- {unowned} commit(s) with no recorded session\n"));
    }
    section
}

/// Cut `text` to at most `max` bytes on a character boundary.
pub(super) fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn record(
    kind: &'static str,
    status: &'static str,
    target: Option<String>,
    code: Option<String>,
    message: Option<String>,
) -> OutcomeActionRecord {
    OutcomeActionRecord {
        kind,
        status,
        target,
        code,
        message,
    }
}

pub(super) fn issue_record(
    kind: &'static str,
    result: &Result<OutcomeIssueResult, String>,
) -> OutcomeActionRecord {
    match result {
        Ok(result) => {
            let status = match result.action {
                OutcomeIssueAction::Created
                | OutcomeIssueAction::Commented
                | OutcomeIssueAction::Resolved => "done",
                OutcomeIssueAction::RateLimited | OutcomeIssueAction::NothingToResolve => "skipped",
                OutcomeIssueAction::Refused => "refused",
            };
            record(
                kind,
                status,
                result.issue_url.clone(),
                result.code.map(str::to_string),
                Some(result.message.clone()),
            )
        }
        Err(error) => record(kind, "failed", None, None, Some(error.clone())),
    }
}

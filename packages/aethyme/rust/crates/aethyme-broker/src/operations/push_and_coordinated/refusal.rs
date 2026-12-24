//! Recognising a GitHub refusal.

use super::*;

/// HTTP statuses with which GitHub rejects a request outright: the request was
/// refused as invalid, unauthorized, conflicting or aimed at nothing, so it was
/// not applied. 408 and 429 are absent on purpose (the request may be retried
/// or may not have been read), as is every 5xx, which says nothing about
/// whether the write landed.
const GITHUB_REJECTION_STATUSES: &[u16] = &[400, 401, 403, 404, 409, 410, 422];

/// Refusal messages `gh` prints when GitHub declines the command's one
/// mutation, or when `gh` itself declines before sending it. Each is tied to
/// the commands whose first and only mutation it can describe.
const GITHUB_REFUSAL_MESSAGES: &[(&str, &str, &str)] = &[
    (
        "pr",
        "update-branch",
        "Cannot update PR branch due to conflicts",
    ),
    ("pr", "merge", "is not mergeable"),
];

/// The GraphQL mutations each single-mutation command sends. `gh` reports a
/// resolver's refusal as `GraphQL: <message> (<mutation>)`; an error naming
/// the command's own mutation is GitHub declining that mutation, so nothing
/// was applied (#549: `Auto merge is not allowed for this repository
/// (enablePullRequestAutoMerge)` write-blocked the repository as unknown).
const GITHUB_GRAPHQL_MUTATIONS: &[(&str, &str, &[&str])] = &[
    (
        "pr",
        "merge",
        &[
            "mergePullRequest",
            "enablePullRequestAutoMerge",
            "disablePullRequestAutoMerge",
            "enqueuePullRequest",
        ],
    ),
    ("pr", "update-branch", &["updatePullRequestBranch"]),
];

/// GraphQL error text that says the server failed rather than refused: the
/// mutation may still have run, so it never counts as a refusal.
const GITHUB_GRAPHQL_AMBIGUOUS: &[&str] = &["Something went wrong", "timeout", "timed out"];

/// The refused mutation and `gh`'s line for it, when stderr carries a GraphQL
/// error naming one of `command action`'s own mutations.
fn github_graphql_refusal<'a>(
    command: &str,
    action: Option<&str>,
    stderr: &'a str,
) -> Option<(&'static str, &'a str)> {
    let (_, _, mutations) =
        GITHUB_GRAPHQL_MUTATIONS
            .iter()
            .find(|(refused_command, refused_action, _)| {
                command == *refused_command && action == Some(*refused_action)
            })?;
    stderr.lines().find_map(|line| {
        let line = line.trim();
        let message = line.split_once("GraphQL: ")?.1;
        if GITHUB_GRAPHQL_AMBIGUOUS.iter().any(|ambiguous| {
            message
                .to_ascii_lowercase()
                .contains(&ambiguous.to_ascii_lowercase())
        }) {
            return None;
        }
        mutations
            .iter()
            .find(|mutation| message.contains(&format!("({mutation})")))
            .map(|mutation| (*mutation, line))
    })
}

/// Every `HTTP <status>` token `gh` printed, in its two spellings:
/// `HTTP 422: Validation Failed (...)` and `gh: Not Found (HTTP 404)`.
pub(super) fn github_http_statuses(stderr: &str) -> Vec<u16> {
    stderr
        .match_indices("HTTP ")
        .filter_map(|(index, _)| {
            let rest = &stderr[index + "HTTP ".len()..];
            let digits = rest.get(..3)?;
            let terminator = rest[3..].chars().next()?;
            (digits.bytes().all(|byte| byte.is_ascii_digit()) && matches!(terminator, ':' | ')'))
                .then(|| digits.parse().ok())
                .flatten()
        })
        .collect()
}

/// Evidence that GitHub definitively refused a coordinated write, so that it
/// had no effect and is safely `failed` rather than `outcome_unknown`.
///
/// Deliberately narrow. A failed write stays unknown unless all of these hold:
/// `gh` exited on its own with its generic error status (not a signal, a
/// crash, or a timeout, which the caller handles before this); the command is
/// one whose refusal can only describe its single mutation, so nothing was
/// applied before the refusal; and stderr carries an explicit server-side or
/// pre-flight rejection. A transport error, a 5xx, or any message not listed
/// here keeps the operation unknown, because a wrong "failed" is what makes a
/// blind retry look safe.
pub(super) fn classify_github_refusal(
    args: &[String],
    exit_code: Option<i32>,
    stderr: &[u8],
) -> Option<serde_json::Value> {
    if exit_code != Some(1) {
        return None;
    }
    let stderr = String::from_utf8_lossy(stderr);
    let statuses = github_http_statuses(&stderr);
    if statuses.iter().any(|status| *status >= 500) {
        return None;
    }
    let command = args.first()?.as_str();
    let action = args.get(1).map(String::as_str);
    // `gh api` sends exactly one request unless it paginates; the other
    // commands here send one mutation.
    let single_request = match (command, action) {
        ("api", _) => !has_any(args, &["--paginate"]),
        ("pr", Some("update-branch" | "merge")) => true,
        _ => false,
    };
    if !single_request {
        return None;
    }
    if let Some(status) = statuses
        .iter()
        .find(|status| GITHUB_REJECTION_STATUSES.contains(status))
    {
        return Some(json!({
            "failure_class": "github_refused",
            "remote_outcome": "rejected",
            "evidence": { "http_status": status },
        }));
    }
    if let Some((mutation, line)) = github_graphql_refusal(command, action, &stderr) {
        return Some(json!({
            "failure_class": "github_refused",
            "remote_outcome": "rejected",
            "evidence": { "graphql_mutation": mutation, "message": line },
        }));
    }
    GITHUB_REFUSAL_MESSAGES
        .iter()
        .find(|(refused_command, refused_action, message)| {
            command == *refused_command
                && action == Some(*refused_action)
                && stderr.contains(message)
        })
        .map(|(_, _, message)| {
            json!({
                "failure_class": "github_refused",
                "remote_outcome": "rejected",
                "evidence": { "message": message },
            })
        })
}

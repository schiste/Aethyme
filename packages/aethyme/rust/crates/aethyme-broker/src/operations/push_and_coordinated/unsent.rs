//! Requests that were never sent.

use super::*;

/// `failure_class` of a push whose Git trace proves no ref update was sent.
pub(super) const PUSH_FAILED_BEFORE_REMOTE_REFS: &str = "push_failed_before_remote_refs_listed";

/// `failure_class` of a `gh` write whose own output proves it sent nothing.
pub(super) const GITHUB_REQUEST_NOT_SENT: &str = "github_request_not_sent";

/// Journal fields for a push that [`GitTransferTrace::ended_before_remote_refs_listed`].
pub(super) fn push_failed_before_remote_refs(planning: &PushPlanning) -> serde_json::Value {
    let mut push = planning.journal_value().unwrap_or_else(|| json!({}));
    push["evidence"] = json!({
        "classification": "failed",
        "source": "git_trace2",
        "reason": "push_ended_before_remote_refs_listed",
        "remote_write_contact": "not_contacted",
    });
    json!({
        "failure_class": PUSH_FAILED_BEFORE_REMOTE_REFS,
        "remote_outcome": "not_sent",
        "remote_write_contact": "not_contacted",
        "recovery": "retry",
        "push_reconciliation": push,
    })
}

/// First lines `gh` prints when its flag and argument parser rejects the
/// command line. pflag and cobra produce these, in English and unlocalised,
/// while parsing -- before gh's own code runs, so before any request.
const GH_ARGUMENT_PARSE_ERRORS: &[&str] = &[
    "unknown flag: ",
    "unknown shorthand flag: ",
    "flag needs an argument: ",
    "bad flag syntax: ",
    "invalid argument \"",
    "required flag(s) ",
    "accepts ",
    "requires at least ",
];

/// Evidence that a failed `gh` write sent no request, so it is safely
/// `failed` rather than `outcome_unknown`.
///
/// Two signatures qualify, both on gh's generic exit status 1 with complete
/// stderr. Argument parsing: the first stderr line is one of
/// [`GH_ARGUMENT_PARSE_ERRORS`] and the command is a built-in gh command
/// (`builtin`: the broker recognised its shape, so it is not an extension
/// or alias that could print anything). Connection: a `gh api` call without
/// `--paginate` -- exactly one request -- whose error says the connection was
/// never established: gh's own DNS message, Go's `dial tcp` (DNS, refused,
/// unreachable, dial timeout, proxy dial), or a certificate or handshake
/// timeout, all of which happen before the request is written. Any HTTP
/// status in stderr means a request reached a server and disqualifies it.
/// Multi-request commands stay unknown: the failed request may follow a
/// mutation that landed. Read or reset errors, response timeouts and any
/// other TLS error stay unknown: they can follow a request that was sent.
pub(super) fn classify_github_unsent_request(
    args: &[String],
    builtin: bool,
    exit_code: Option<i32>,
    stderr: &[u8],
) -> Option<serde_json::Value> {
    if exit_code != Some(1) {
        return None;
    }
    let stderr = String::from_utf8_lossy(stderr);
    let first_line = stderr.lines().find(|line| !line.trim().is_empty())?.trim();
    // Only the matched prefix is journaled: the rest of the line can echo
    // an argument verbatim, and arguments may carry secrets.
    if builtin
        && let Some(prefix) = GH_ARGUMENT_PARSE_ERRORS
            .iter()
            .find(|prefix| first_line.starts_with(**prefix))
    {
        return Some(json!({
            "failure_class": GITHUB_REQUEST_NOT_SENT,
            "remote_outcome": "not_sent",
            "recovery": "fix_arguments",
            "evidence": { "signature": "argument_parse", "parser_error": prefix.trim_end() },
        }));
    }
    let single_request =
        args.first().map(String::as_str) == Some("api") && !gh_api_may_paginate(args);
    if !single_request || !github_http_statuses(&stderr).is_empty() {
        return None;
    }
    let lines = stderr.lines().map(str::trim).collect::<Vec<_>>();
    let signature = if lines
        .iter()
        .any(|line| line.starts_with("error connecting to "))
        && lines.contains(&"check your internet connection or https://githubstatus.com")
    {
        "dns_resolution"
    } else if lines
        .iter()
        .any(|line| line.starts_with("dial tcp ") || line.contains(": dial tcp "))
    {
        "connection_not_established"
    } else if lines.iter().any(|line| {
        line.contains("net/http: TLS handshake timeout")
            || line.contains("tls: failed to verify certificate")
            || line.contains("x509: certificate")
    }) {
        "tls_handshake"
    } else {
        return None;
    };
    Some(json!({
        "failure_class": GITHUB_REQUEST_NOT_SENT,
        "remote_outcome": "not_sent",
        "recovery": "retry",
        "evidence": { "signature": signature },
    }))
}

/// Whether a `gh api` command line may send more than one request.
///
/// `--paginate` in any spelling other than an explicit `--paginate=false`,
/// and `--slurp` (which only works with pagination), count. A boolean value
/// pflag would also read as false (`0`, `f`, ...) still counts: erring
/// towards "may paginate" only keeps a write unknown.
fn gh_api_may_paginate(args: &[String]) -> bool {
    args.iter().any(|arg| {
        arg == "--paginate"
            || arg == "--slurp"
            || arg.starts_with("--slurp=")
            || arg
                .strip_prefix("--paginate=")
                .is_some_and(|value| value != "false")
    })
}

pub(super) fn classify_github_unsent_request_if_complete(
    args: &[String],
    builtin: bool,
    exit_code: Option<i32>,
    stderr: &[u8],
    stderr_truncated: bool,
) -> Option<serde_json::Value> {
    if stderr_truncated {
        return None;
    }
    classify_github_unsent_request(args, builtin, exit_code, stderr)
}

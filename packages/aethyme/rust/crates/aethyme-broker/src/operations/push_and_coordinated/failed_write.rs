//! The outcome of a failed remote write.

use super::*;

/// The phase-telemetry counter for how a failed remote write was settled.
///
/// `*_by_remote_read` only when the journal shows a post-failure remote
/// observation decided it: the push re-read recorded what each destination
/// held, or the create observation listed the collection. Anything else
/// (a URL `gh` printed, a future path that sets no `failure_class`) is
/// counted as `*_other` rather than claimed as a remote read.
pub(super) fn failed_remote_write_outcome(
    status: OperationStatus,
    details: &serde_json::Value,
) -> &'static str {
    let settled_by_remote_read = details["push_reconciliation"]["evidence"]["destinations"]
        .is_array()
        || details["create_reconciliation"]["evidence"]["source"] == "post_create_observation";
    match details["failure_class"].as_str() {
        Some(PUSH_FAILED_BEFORE_REMOTE_REFS) => "remote_write_failed_before_remote_refs",
        Some(GITHUB_REQUEST_NOT_SENT) => "remote_write_failed_request_not_sent",
        Some("github_refused") => "remote_write_failed_refused",
        Some("repeatable_fetch_failed") => "remote_write_failed_repeatable_fetch",
        Some(fetch_settlement::EXITED_FETCH_FAILED) => "remote_write_failed_exited_fetch",
        _ => match status {
            OperationStatus::Failed if settled_by_remote_read => {
                "remote_write_failed_by_remote_read"
            }
            OperationStatus::Failed => "remote_write_failed_other",
            OperationStatus::Succeeded if settled_by_remote_read => {
                "remote_write_succeeded_by_remote_read"
            }
            OperationStatus::Succeeded => "remote_write_succeeded_other",
            OperationStatus::OutcomeUnknown => "remote_write_outcome_unknown",
            _ => "remote_write_outcome_other",
        },
    }
}

/// Whether every URL `remote` pushes to is reached through a transport built
/// into Git (ssh, http(s), git, file or a local path), so that the push's
/// ref listing runs only Git's own code.
///
/// A remote helper -- `<helper>::<address>`, a URL scheme Git hands to
/// `git-remote-<scheme>`, `ext::`, or `remote.<name>.vcs` -- runs arbitrary
/// code while listing refs, so a push through one proves nothing by where it
/// died. The URLs are Git's effective push URLs (`remote get-url --push
/// --all`, rewrites applied), read raw: the resolved target keeps only a
/// sanitized spelling that drops a helper prefix. Any read that fails counts
/// as not built-in.
pub(super) fn push_remote_uses_builtin_transports(cwd: &Path, remote: &str) -> bool {
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return false;
    };
    if repo.config_get(&format!("remote.{remote}.vcs")).is_some() {
        return false;
    }
    let Ok(urls) = repo.remote_push_urls(remote) else {
        return false;
    };
    !urls.is_empty() && urls.iter().all(|url| is_builtin_transport_url(url))
}

/// Git's own transport selection (`transport_get`), restricted to transports
/// that need no helper beyond the ones Git ships for HTTP.
pub(in super::super) fn is_builtin_transport_url(url: &str) -> bool {
    // A leading run of URL-scheme characters followed by `::` names a remote
    // helper, whatever follows (`ext::`, `gcrypt::rsync://...`).
    let scheme_len = url
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'-' | b'.'))
        .count();
    if url.is_empty() || url[scheme_len..].starts_with("::") {
        return false;
    }
    match url.split_once("://") {
        Some((scheme, _)) => {
            scheme.len() == scheme_len
                && ["http", "https", "ssh", "git+ssh", "ssh+git", "git", "file"]
                    .iter()
                    .any(|builtin| scheme.eq_ignore_ascii_case(builtin))
        }
        // `host:path` is SSH; anything else is a local path.
        None => true,
    }
}

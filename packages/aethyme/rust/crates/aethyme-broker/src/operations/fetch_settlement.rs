//! When a coordinated `git fetch` that exited non-zero is settled as `failed`.
//!
//! A fetch only writes the local repository, so once its process has exited
//! there is nothing on the remote to inspect. That holds only while the
//! command ran nothing but Git's own fetch: every option must be one listed
//! here, and the remote must use a transport built into Git with no
//! configured upload-pack or helper. Anything else, a signal included, keeps
//! the general unknown-outcome handling.

use std::path::Path;

use serde_json::json;

use super::push_and_coordinated::is_builtin_transport_url;

/// `details.failure_class` of a fetch settled by [`settle_exited_fetch`].
pub(super) const EXITED_FETCH_FAILED: &str = "fetch_exited_with_error";

pub(super) const FAILED_FETCH_MESSAGE: &str = "git fetch exited with an error. It cannot have written to the remote, but local refs may already have moved; running it again is safe.";

const FLAGS: &[&str] = &[
    "--append",
    "--atomic",
    "--dry-run",
    "--force",
    "--keep",
    "--no-auto-gc",
    "--no-auto-maintenance",
    "--no-progress",
    "--no-prune",
    "--no-prune-tags",
    "--no-recurse-submodules",
    "--no-show-forced-updates",
    "--no-tags",
    "--no-write-commit-graph",
    "--no-write-fetch-head",
    "--porcelain",
    "--progress",
    "--prune",
    "--prune-tags",
    "--quiet",
    "--recurse-submodules=no",
    "--show-forced-updates",
    "--tags",
    "--update-head-ok",
    "--verbose",
    "--write-commit-graph",
    "--write-fetch-head",
    "-P",
    "-a",
    "-f",
    "-k",
    "-n",
    "-p",
    "-q",
    "-t",
    "-v",
];

/// Options understood only in their one-argument `name=value` spelling.
const VALUE_OPTIONS: &[&str] = &[
    "--deepen=",
    "--depth=",
    "--filter=",
    "--negotiation-tip=",
    "--refmap=",
    "--shallow-exclude=",
    "--shallow-since=",
];

/// The remote and refspecs of a `fetch` spelled only with understood options
/// and no global option. `None` for anything else.
fn understood_fetch_operands(args: &[String]) -> Option<Vec<&str>> {
    let [command, tail @ ..] = args else {
        return None;
    };
    if command != "fetch" {
        return None;
    }
    let mut operands = Vec::new();
    let mut options_ended = false;
    for argument in tail.iter().map(String::as_str) {
        if !options_ended && argument == "--" {
            options_ended = true;
        } else if !options_ended && argument.starts_with('-') {
            let known = FLAGS.contains(&argument)
                || VALUE_OPTIONS
                    .iter()
                    .any(|option| argument.starts_with(option));
            if !known {
                return None;
            }
        } else if argument.starts_with('-') || argument.contains("::") {
            return None;
        } else {
            operands.push(argument);
        }
    }
    Some(operands)
}

/// Whether fetching from the configured `remote` runs only Git's own code.
/// Any read that fails counts as no.
fn fetch_runs_only_git(cwd: &Path, remote: &str) -> bool {
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return false;
    };
    ["vcs", "uploadpack"]
        .iter()
        .all(|key| repo.config_get(&format!("remote.{remote}.{key}")).is_none())
        && repo
            .remote_url(remote)
            .is_ok_and(|url| is_builtin_transport_url(&url))
}

/// The journal fields that settle an exited fetch as `failed`, or `None` to
/// keep the general handling. `exit_code` is `None` for a process ended by a
/// signal. `default_remote` is the remote Git chose when the command names
/// none.
pub(super) fn settle_exited_fetch(
    args: &[String],
    exit_code: Option<i32>,
    cwd: &Path,
    default_remote: Option<&str>,
) -> Option<serde_json::Value> {
    if exit_code.is_none_or(|code| code == 0) {
        return None;
    }
    let operands = understood_fetch_operands(args)?;
    let remote = operands.first().copied().or(default_remote)?;
    let _span = crate::phase_telemetry::span("failed_fetch_settle");
    fetch_runs_only_git(cwd, remote).then(|| {
        json!({
            "failure_class": EXITED_FETCH_FAILED,
            "remote_outcome": "not_applicable",
            "recovery": "fetch_again",
            "message": FAILED_FETCH_MESSAGE,
        })
    })
}

#[cfg(test)]
#[path = "fetch_settlement_tests.rs"]
mod tests;

//! Validating a repository for a lane.

use super::*;

/// Environment selectors that can change a coordinated Git resource footprint.
pub(in super::super) const GIT_REPOSITORY_ROUTING_ENV_NAMES: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
    "GIT_SHALLOW_FILE",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_REPLACE_REF_BASE",
    "GIT_EXEC_PATH",
];

/// Reject hidden ref writers and set-expanding refmaps rather than assuming
/// that command-line operands alone constrain an arbitrary Git configuration.
///
/// `session_branch_hooks` is true only for a push of the caller's own session
/// branch while `coordination.session_hooks_hold_repository_lock` is off: the
/// repository's hooks still run inside the push exactly as before, but they do
/// not force the repository-wide lane.
pub(in super::super) fn validate_repository(
    cwd: &Path,
    args: &[String],
    deadline: AdmissionDeadline,
    repository: &str,
    session_branch_hooks: bool,
) -> Result<(), BrokerOpError> {
    use std::os::unix::fs::MetadataExt;
    for name in GIT_REPOSITORY_ROUTING_ENV_NAMES.iter().copied().chain([
        "GIT_SSH_COMMAND",
        "GIT_SSH",
        "GIT_PROXY_COMMAND",
    ]) {
        if std::env::var_os(name).is_some() {
            return Err(unavailable("ambient Git routing or transport override"));
        }
    }
    let common = common_directory(cwd)?;
    let metadata = std::fs::metadata(&common).map_err(|source| BrokerOpError::OperationIo {
        path: common.clone(),
        source,
    })?;
    if !metadata.is_dir() || metadata.ino() == 0 {
        return Err(unavailable("common Git directory identity is unavailable"));
    }
    if common
        .join("shallow")
        .try_exists()
        .map_err(|_| unavailable("shallow state is unreadable"))?
    {
        return Err(unavailable(
            "shallow repository has an additional write footprint",
        ));
    }
    let named_push = strict_push(args).is_some_and(|push| push.named_remote());
    // A `reference-transaction` hook sees, and can extend, every ref update,
    // so it always widens. A session branch's own `pre-push` hook does not,
    // unless the repository opted out.
    let hooks: &[&str] = if fetch_footprint(args).is_some()
        || (session_branch_hooks && strict_push(args).is_some())
    {
        &["reference-transaction"]
    } else {
        &["reference-transaction", "pre-push"]
    };
    refuse_hooks(cwd, &common, hooks, deadline, repository)?;
    if resource_scope(args).is_none() {
        return Err(unavailable("unrecognized resource profile"));
    }
    let output = probe(
        cwd,
        &[
            "config",
            "--null",
            "--get-regexp",
            r"^(remote\..*\.(fetch|vcs|uploadpack|receivepack|mirror|pushurl)|core\.(hookspath|sshcommand)|extensions\..*|url\..*\.(insteadof|pushinsteadof)|protocol\.ext\.allow)$",
        ],
        deadline,
        repository,
    )?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(unavailable("Git configuration inventory failed"));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| unavailable("non-UTF-8 configuration inventory"))?;
    for entry in text.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((key, value)) = entry.split_once('\n') else {
            return Err(unavailable("malformed Git configuration"));
        };
        let key = key.to_ascii_lowercase();
        if key == "core.hookspath" {
            continue;
        }
        if key.ends_with(".mirror") || key.ends_with(".pushurl") {
            // A mirror or a separate push URL changes what a push to a
            // configured remote name writes; fetches and URL pushes ignore it.
            if named_push {
                return Err(unavailable(
                    "a mirror or push URL changes this remote's push footprint",
                ));
            }
            continue;
        }
        // `extensions.worktreeConfig` only makes Git also read the current
        // worktree's `config.worktree`. This inventory runs in that worktree,
        // so every key that file sets is already in front of us and judged
        // like any other: the extension itself writes no ref and moves no
        // transport. Linked-worktree tooling (`git sparse-checkout`, editors)
        // sets it, which kept every session push in such repositories wide.
        // `extensions.relativeWorktrees` only stores linked-worktree paths
        // relative to each other (git worktree add/move/repair); it reads no
        // transport setting and writes no ref. Repositories that use relative
        // worktrees kept every session push wide, and so kept the pre-push
        // hook inside the push, for that alone.
        if key == "extensions.worktreeconfig" || key == "extensions.relativeworktrees" {
            continue;
        }
        if key == "core.sshcommand" {
            return Err(unavailable("a custom SSH command needs the wide lane"));
        }
        if key.starts_with("extensions.") {
            return Err(unavailable(&format!(
                "repository extension {key} needs the wide lane"
            )));
        }
        if key.starts_with("url.") {
            return Err(unavailable("a URL rewrite needs the wide lane"));
        }
        if key == "protocol.ext.allow" {
            return Err(unavailable("the ext transport needs the wide lane"));
        }
        if key.ends_with(".vcs") || key.ends_with(".uploadpack") || key.ends_with(".receivepack") {
            return Err(unavailable(
                "a custom remote helper or pack program needs the wide lane",
            ));
        }
        if let Some(remote) = key
            .strip_prefix("remote.")
            .and_then(|key| key.strip_suffix(".fetch"))
        {
            if !ref_component(remote)
                || remote.contains('/')
                || value != format!("+refs/heads/*:refs/remotes/{remote}/*")
            {
                return Err(unavailable("nonstandard remote fetch mapping"));
            }
        } else {
            return Err(unavailable("unrecognized Git configuration evidence"));
        }
    }
    Ok(())
}

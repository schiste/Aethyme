//! Repository identity of an operation.

use super::*;

/// Whether a parsed Git command can have changed a remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitOperationKind {
    Local,
    Remote,
    Unknown,
}

pub(super) fn git_operation_kind(args: &[String]) -> GitOperationKind {
    let Some(args) = git_subcommand_args(args) else {
        return GitOperationKind::Unknown;
    };
    if matches!(
        args.first().map(String::as_str),
        Some("clone" | "fetch" | "pull" | "push" | "ls-remote" | "submodule")
    ) || (args.first().map(String::as_str) == Some("remote")
        && args
            .get(1)
            .is_some_and(|arg| matches!(arg.as_str(), "show" | "prune" | "update")))
    {
        GitOperationKind::Remote
    } else if classify_git(args).is_some() {
        GitOperationKind::Local
    } else {
        GitOperationKind::Unknown
    }
}

/// Coordination key for a Git command that resolves no remote of its own.
///
/// `None` means the checkout has no single usable `origin`. That is a fallback,
/// not a failure: a repository whose remote cannot be resolved cannot be the
/// target of a remote operation either, so no other spelling can collide with
/// whatever the caller falls back to.
///
/// A caller assertion that contradicts `origin` is refused rather than accepted
/// under its own private key, which is the rule remote commands already apply.
pub(super) fn canonical_local_repository(
    cwd: &Path,
    assertion: Option<&str>,
) -> Result<Option<String>, BrokerOpError> {
    let Ok(repo) = crate::GitRepo::discover(cwd) else {
        return Ok(None);
    };
    local_repository_coordination_key(&repo, assertion)
}

pub(super) fn local_repository_coordination_key(
    repo: &crate::GitRepo,
    assertion: Option<&str>,
) -> Result<Option<String>, BrokerOpError> {
    match repo.resolve_remote_target("origin", assertion) {
        Ok(target) => Ok(Some(target.coordination_key)),
        Err(crate::RemoteTargetError::AssertionMismatch {
            assertion,
            resolved,
        }) => Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: format!(
                "--repo {assertion:?} does not match the repository this checkout's origin identifies ({resolved:?})"
            ),
        }),
        Err(_) => Ok(None),
    }
}

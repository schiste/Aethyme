//! Validating a session commit.

use super::*;

/// Prove a commit is confined to `session_branch` in the session's own linked
/// worktree, and return the branch ref it writes.
///
/// A commit writes the checked-out branch ref, that worktree's index and
/// `HEAD`, and objects. Objects, `packed-refs` and `gc --auto` are protected
/// by Git's own lock files. Anything not proven here keeps the
/// repository-wide lane: the main checkout, a detached or foreign `HEAD`, a
/// closed session, or an ambient override that could reroute the repository.
pub(in super::super) fn validate_session_commit(
    cwd: &Path,
    main_root: &Path,
    session_worktree: &Path,
    session_branch: &str,
    deadline: AdmissionDeadline,
    repository: &str,
) -> Result<String, BrokerOpError> {
    for name in GIT_REPOSITORY_ROUTING_ENV_NAMES {
        if std::env::var_os(name).is_some() {
            return Err(unavailable("ambient Git routing override"));
        }
    }
    if !ref_component(session_branch) {
        return Err(unavailable("session branch is not a plain branch name"));
    }
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();
    let checkout = crate::GitRepo::discover(cwd)?;
    let root = canonical(checkout.root());
    if root.is_none() || root != canonical(session_worktree) {
        return Err(unavailable(
            "the commit does not run in the session's worktree",
        ));
    }
    if root == canonical(main_root) {
        return Err(unavailable(
            "a main-checkout commit keeps the repository lane",
        ));
    }
    if common_lock_key(cwd)? != common_lock_key(main_root)? {
        return Err(unavailable("the worktree belongs to another repository"));
    }
    // As for fetches and pushes: a `reference-transaction` hook sees and can
    // extend every ref update, so it keeps the commit repository-wide.
    refuse_hooks(
        cwd,
        &common_directory(cwd)?,
        &["reference-transaction"],
        deadline,
        repository,
    )?;
    let head = probe(cwd, &["symbolic-ref", "-q", "HEAD"], deadline, repository)?;
    let branch_ref = format!("refs/heads/{session_branch}");
    if !head.status.success() || head.stdout.trim_ascii() != branch_ref.as_bytes() {
        return Err(unavailable("HEAD is not the session's own branch"));
    }
    Ok(branch_ref)
}

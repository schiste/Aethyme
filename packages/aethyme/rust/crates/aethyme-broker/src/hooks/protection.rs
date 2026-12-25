//! Refusing unowned updates of protected branches.

use super::*;

/// Fail closed at Git's write boundary when this machine has opted into
/// broker coordination. Repositories without local broker state retain the
/// cheap no-op behavior expected by contributors who have not deployed
/// Aethyme locally.
pub(super) fn enforce_protected_branch_session(
    checkout: &GitRepo,
    main_root: &Path,
) -> Result<Option<i64>, HooksError> {
    let shared_activation = checkout
        .git_common_dir()?
        .join(crate::init::ACTIVATION_MARKER_RELPATH)
        .is_file();
    if !shared_activation && !main_root.join(crate::BROKER_DB_RELPATH).exists() {
        return Ok(None);
    }

    let branch = checkout.current_branch()?;
    let store = BrokerStore::open_snapshot_in_repo(main_root)?;
    let worktree = checkout.root().to_string_lossy().into_owned();
    let session = store
        .session_for_worktree(&worktree)?
        .filter(|session| session.branch == branch && !session.status.is_closed());
    if !protected_branches(checkout).contains(&branch) {
        return Ok(session.map(|session| session.id));
    }
    let session = session.ok_or_else(|| HooksError::SessionRequired {
        branch: branch.clone(),
        worktree: worktree.clone(),
        adopt_command: adopt_command(&worktree, &checkout.staged_files().unwrap_or_default()),
    })?;

    if let Some((upstream, upstream_head)) = checkout.tracking_upstream() {
        let head = checkout.head_commit()?;
        let ahead = checkout.commit_count_between(&upstream_head, &head)?;
        let behind = checkout.commit_count_between(&head, &upstream_head)?;
        if behind > 0 {
            return Err(HooksError::ProtectedBranchDiverged {
                branch,
                upstream,
                ahead,
                behind,
                session_id: session.id,
            });
        }
    }
    Ok(Some(session.id))
}

pub(crate) fn protected_branches(checkout: &GitRepo) -> BTreeSet<String> {
    let mut branches = BTreeSet::from(["aethyme/integration".to_string()]);
    if let Some(remote_head) = checkout.symbolic_ref("refs/remotes/origin/HEAD")
        && let Some(branch) = remote_head.strip_prefix("refs/remotes/origin/")
    {
        branches.insert(branch.to_string());
    }
    for conventional in ["main", "master"] {
        if checkout
            .resolve_ref(&format!("refs/heads/{conventional}"))
            .is_some()
        {
            branches.insert(conventional.to_string());
        }
    }
    branches
}

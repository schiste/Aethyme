//! Inspecting who owns a root.

use super::*;

pub(super) fn inspect_owner(owner: &Path, host_root: &Path) -> Result<OwnerSources, String> {
    let checkout = GitRepo::discover(owner)
        .map_err(|error| format!("owning repository cannot be inspected: {error}"))?;
    let discovered_main = checkout
        .main_root()
        .map_err(|error| format!("owning repository main root cannot be resolved: {error}"))?;
    if normalise(&discovered_main) != normalise(owner) {
        return Err(format!(
            "owning repository marker points at {}, but Git resolves its main checkout to {}; no stray directory is swept",
            owner.display(),
            discovered_main.display()
        ));
    }
    let worktrees = checkout
        .worktree_inventory()
        .map_err(|error| format!("Git worktree registrations cannot be inspected: {error}"))?;
    let mut git_registered = BTreeSet::new();
    let mut checked_out = BTreeMap::<String, Vec<PathBuf>>::new();
    for worktree in &worktrees {
        let path = normalise_absolute(&worktree.path, owner);
        if is_direct_child(&path, host_root) {
            git_registered.insert(path.clone());
        }
        if !worktree.prunable
            && worktree.path.exists()
            && let Some(branch) = worktree.branch.as_deref()
        {
            checked_out
                .entry(
                    branch
                        .strip_prefix("refs/heads/")
                        .unwrap_or(branch)
                        .to_string(),
                )
                .or_default()
                .push(path);
        }
    }

    let store_path = owner.join(crate::BROKER_DB_RELPATH);
    if !is_regular_file(&store_path) {
        return Err(format!(
            "session ledger is missing or is not a regular file at {}; no stray directory is swept",
            store_path.display()
        ));
    }
    let store = BrokerStore::open_snapshot_at_in_repo(owner, &store_path).map_err(|source| {
        format!(
            "owner-scoped session ledger and root binding cannot be inspected at {}: {source}; no root is swept",
            store_path.display()
        )
    })?;
    let worktree_root_binding = store
        .repository_worktree_binding()
        .map_err(|source| {
            format!(
                "repository worktree-root binding cannot be inspected at {}: {source}; no root is swept",
                store_path.display()
            )
        })?;
    let mut ledger_claimed = BTreeMap::<PathBuf, Vec<i64>>::new();
    let mut all_cleaned = BTreeMap::<PathBuf, bool>::new();
    let uncleared_sessions = store
        .live_sessions()
        .map_err(|error| format!("live session ledger cannot be read: {error}"))?;
    let mut sessions = uncleared_sessions.clone();
    sessions.extend(
        store
            .cleaned_sessions()
            .map_err(|error| format!("closed session ledger cannot be read: {error}"))?,
    );
    let mut session_ids_by_branch = BTreeMap::<String, Vec<i64>>::new();
    let mut uncleared_ids_by_branch = BTreeMap::<String, Vec<i64>>::new();
    for session in &sessions {
        let branch = session
            .branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&session.branch);
        if !branch.is_empty() {
            session_ids_by_branch
                .entry(branch.to_string())
                .or_default()
                .push(session.id);
        }
    }
    for session in &uncleared_sessions {
        let branch = session
            .branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&session.branch);
        if !branch.is_empty() {
            uncleared_ids_by_branch
                .entry(branch.to_string())
                .or_default()
                .push(session.id);
        }
    }
    for ids in session_ids_by_branch.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }
    for ids in uncleared_ids_by_branch.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }
    for paths in checked_out.values_mut() {
        paths.sort();
        paths.dedup();
    }
    // Resolved from the repository, never from a session record: an adopted
    // main checkout's ledger row names the default branch, and reporting it
    // as session-owned would invite a later cleanup to review it for removal.
    let mut shared_branches = vec![crate::merge::PromoteConfig::load(owner).branch];
    match checkout
        .upstream_default()
        .and_then(|(upstream, _)| upstream.split_once('/').map(|(_, b)| b.to_string()))
    {
        Some(branch) => shared_branches.push(branch),
        None => shared_branches.extend(["main".to_string(), "master".to_string()]),
    }
    let branch_tips = checkout.local_branch_tips();
    let session_branch_inventory_complete = branch_tips.is_some();
    let session_branches = branch_tips
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(reference, head)| {
            let name = reference.strip_prefix("refs/heads/")?;
            let session_ids = session_ids_by_branch.remove(name).unwrap_or_default();
            let ownership = if shared_branches.iter().any(|shared| shared == name) {
                if session_ids.is_empty() {
                    return None;
                }
                StorageBranchOwnership::Shared
            } else if session_ids.is_empty() {
                if !name.starts_with("agent/") {
                    return None;
                }
                StorageBranchOwnership::Unknown
            } else {
                StorageBranchOwnership::SessionLedger
            };
            let uncleared_session_ids = uncleared_ids_by_branch.remove(name).unwrap_or_default();
            let checked_out_paths = checked_out.remove(name).unwrap_or_default();
            let retention_reason = if ownership == StorageBranchOwnership::Shared {
                "the repository's integration or default branch; it is never session-owned or removable".into()
            } else if !uncleared_session_ids.is_empty() {
                "one or more sessions remain in the broker ledger; retain this branch until their lifecycle is resolved".into()
            } else if !checked_out_paths.is_empty() {
                "a registered Git worktree still checks out this branch; retain it while that checkout exists".into()
            } else if ownership == StorageBranchOwnership::Unknown {
                "the branch uses the broker agent namespace but has no ledger owner; ownership is unknown and requires review".into()
            } else {
                "a historical session record owns this ref, but delivery proof and cleanup eligibility must be reviewed before removal".into()
            };
            Some(StorageBranchEntry {
                name: name.to_string(),
                head,
                session_ids,
                uncleared_session_ids,
                checked_out_paths,
                ownership,
                retention_reason,
            })
        })
        .collect::<Vec<_>>();
    let mut session_branches = session_branches;
    session_branches.sort_by(|left, right| left.name.cmp(&right.name));
    for session in sessions {
        let path = normalise_absolute(Path::new(&session.worktree_path), owner);
        if is_direct_child(&path, host_root) {
            // One live or retained claim is enough to keep the path loud: a
            // directory can be reused by a later session.
            let cleaned = session.cleanup_state == crate::SessionCleanupState::Cleaned;
            *all_cleaned.entry(path.clone()).or_insert(true) &= cleaned;
            ledger_claimed.entry(path).or_default().push(session.id);
        }
    }
    for session_ids in ledger_claimed.values_mut() {
        session_ids.sort_unstable();
    }
    let retired = all_cleaned
        .into_iter()
        .filter_map(|(path, cleaned)| cleaned.then_some(path))
        .collect();
    Ok(OwnerSources {
        git_registered,
        ledger_claimed,
        session_branch_inventory_complete,
        session_branches,
        worktree_root_binding_state: worktree_root_binding.state,
        worktree_root_binding_path: worktree_root_binding.worktree_root,
        retired,
    })
}

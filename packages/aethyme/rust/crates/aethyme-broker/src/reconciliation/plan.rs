//! Building the reconcile plan commit by commit.

use super::*;

pub(super) fn build_reconciliation_plan(
    repo: &crate::git::GitRepo,
    queue: &[MergeQueueEntry],
    upstream_head: &str,
    old_integration: &str,
) -> Result<IntegrationReconcilePlan, BrokerOpError> {
    // Without a deadline the plan always completes.
    Ok(
        build_reconciliation_plan_within(repo, queue, upstream_head, old_integration, None)?
            .unwrap_or_else(|| unreachable!("a plan without a deadline cannot expire")),
    )
}

/// [`build_reconciliation_plan`], giving up with `None` once `deadline`
/// passes between commits. Only reporting passes a deadline.
fn build_reconciliation_plan_within(
    repo: &crate::git::GitRepo,
    queue: &[MergeQueueEntry],
    upstream_head: &str,
    old_integration: &str,
    deadline: Option<std::time::Instant>,
) -> Result<Option<IntegrationReconcilePlan>, BrokerOpError> {
    let expired = || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
    let common_base = repo.merge_base(upstream_head, old_integration)?;
    let upstream_commits = repo.first_parent_commits_between_oldest(&common_base, upstream_head)?;
    let integration_commits =
        repo.first_parent_commits_between_oldest(&common_base, old_integration)?;

    // Parents and patch ids for both layers in two Git processes, not five
    // per commit (#460): on a repository whose integration drifted hundreds
    // of commits behind upstream, the per-commit chain is what kept
    // `status --refresh` running for minutes.
    let layered: Vec<String> = upstream_commits
        .iter()
        .chain(&integration_commits)
        .cloned()
        .collect();
    let shapes = repo.commit_shapes(&layered)?;
    let with_parent: Vec<String> = layered
        .iter()
        .filter(|commit| {
            shapes
                .get(*commit)
                .is_some_and(|shape| !shape.parents.is_empty())
        })
        .cloned()
        .collect();
    let patch_ids = repo.first_parent_patch_ids(&with_parent)?;
    // Every layered commit descends from `common_base`, so it is an ancestor
    // of a head exactly when that head's `common_base..head` range lists it.
    let upstream_reach: BTreeSet<String> = repo
        .commits_between_oldest(&common_base, upstream_head)?
        .into_iter()
        .collect();
    let integration_reach: BTreeSet<String> = repo
        .commits_between_oldest(&common_base, old_integration)?
        .into_iter()
        .collect();
    let known = |commit: &String, reach: &BTreeSet<String>| KnownCommit {
        parents: shapes
            .get(commit)
            .map(|shape| shape.parents.clone())
            .unwrap_or_default(),
        patch_id: patch_ids.get(commit).cloned(),
        reaches_other_side: reach.contains(commit),
    };

    let mut upstream_by_patch: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for commit in &upstream_commits {
        if let Some(patch_id) = patch_ids.get(commit) {
            upstream_by_patch
                .entry(patch_id.clone())
                .or_default()
                .push(commit.clone());
        }
    }
    let mut integration_by_patch: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for commit in &integration_commits {
        if let Some(patch_id) = patch_ids.get(commit) {
            integration_by_patch
                .entry(patch_id.clone())
                .or_default()
                .push(commit.clone());
        }
    }

    let recorded: BTreeMap<String, &MergeQueueEntry> = queue
        .iter()
        .filter(|entry| entry.status == MergeStatus::Promoted)
        .filter_map(|entry| promoted_commit(entry).map(|commit| (commit, entry)))
        .collect();
    let mut commits = Vec::new();
    for commit in &upstream_commits {
        if expired() {
            return Ok(None);
        }
        commits.push(reconcile_commit(
            repo,
            commit,
            IntegrationReconcileCommitOrigin::UpstreamOnlyExternalWork,
            None,
            &integration_by_patch,
            old_integration,
            Some(known(commit, &integration_reach)),
        )?);
    }
    for commit in &integration_commits {
        if expired() {
            return Ok(None);
        }
        let queue_entry = recorded.get(commit).copied();
        commits.push(reconcile_commit(
            repo,
            commit,
            if queue_entry.is_some() {
                IntegrationReconcileCommitOrigin::RecordedPromotedWork
            } else {
                IntegrationReconcileCommitOrigin::UnrecordedIntegrationCommit
            },
            queue_entry,
            &upstream_by_patch,
            upstream_head,
            Some(known(commit, &upstream_reach)),
        )?);
    }
    // Terminal statuses are skipped whether or not their commit still exists.
    // An entry that never landed has nothing to line up against upstream, and
    // nothing keeps its commit alive once git collects it -- so reading its
    // parents aborts the whole pass on `bad object` (#268). A *pending* entry
    // with a missing commit is a different matter and is deliberately left to
    // fail loudly: that state should not occur, and silence would hide it.
    for entry in queue.iter().filter(|entry| {
        !matches!(
            entry.status,
            MergeStatus::Promoted
                | MergeStatus::ExternallyLanded
                | MergeStatus::Superseded
                | MergeStatus::Rejected
        )
    }) {
        commits.push(reconcile_commit(
            repo,
            &entry.head_commit,
            IntegrationReconcileCommitOrigin::PendingQueueEntry,
            Some(entry),
            &upstream_by_patch,
            upstream_head,
            None,
        )?);
    }

    Ok(Some(IntegrationReconcilePlan {
        common_base,
        commits,
    }))
}

fn reconcile_commit(
    repo: &crate::git::GitRepo,
    commit: &str,
    origin: IntegrationReconcileCommitOrigin,
    queue_entry: Option<&MergeQueueEntry>,
    other_side_by_patch: &BTreeMap<String, Vec<String>>,
    other_side_head: &str,
    known: Option<KnownCommit>,
) -> Result<IntegrationReconcileCommit, BrokerOpError> {
    let (parents, patch_id, reaches_other_side) = match known {
        Some(known) => (known.parents, known.patch_id, known.reaches_other_side),
        None => {
            let parents = repo.commit_parents(commit)?;
            let patch_id = if let Some(parent) = parents.first() {
                repo.patch_id_between(parent, commit)?
            } else {
                None
            };
            let reaches = repo.is_ancestor(commit, other_side_head);
            (parents, patch_id, reaches)
        }
    };
    let files = if let Some(parent) = parents.first() {
        repo.changed_between(parent, commit)?
    } else {
        Vec::new()
    };
    let (equivalence, matching_commits) = if reaches_other_side {
        (
            IntegrationReconcileEquivalence::Exact,
            vec![commit.to_string()],
        )
    } else if let Some(matches) = patch_id
        .as_ref()
        .and_then(|patch_id| other_side_by_patch.get(patch_id))
    {
        if matches.len() == 1 {
            (
                IntegrationReconcileEquivalence::PatchEquivalent,
                matches.clone(),
            )
        } else {
            (IntegrationReconcileEquivalence::Ambiguous, matches.clone())
        }
    } else {
        (IntegrationReconcileEquivalence::None, Vec::new())
    };
    Ok(IntegrationReconcileCommit {
        commit: commit.to_string(),
        parents,
        origin,
        equivalence,
        matching_commits,
        patch_id,
        content_empty: files.is_empty(),
        files,
        queue_entry_id: queue_entry.map(|entry| entry.id),
        session_id: queue_entry.map(|entry| entry.session_id),
        queue_status: queue_entry.map(|entry| entry.status),
        unrecorded_resolution: None,
        replayed_commit: None,
        conflicts: Vec::new(),
        execution_evidence: None,
    })
}

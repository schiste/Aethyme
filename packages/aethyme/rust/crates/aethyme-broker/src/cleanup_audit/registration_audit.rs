//! Auditing a registration no session owns.

use super::*;

impl Broker {
    pub(super) fn audit_unowned_registration(
        &self,
        entry: &GitWorktreeInfo,
        target: &AuditTarget,
        landing_cache: &mut LandingVerdictCache,
    ) -> AuditItem {
        let path = entry.path.to_string_lossy().into_owned();
        let branch = entry.branch.as_deref().map(|branch| {
            branch
                .strip_prefix("refs/heads/")
                .unwrap_or(branch)
                .to_string()
        });
        if entry.prunable || !entry.path.exists() {
            return AuditItem {
                path: Some(path),
                owner: AuditOwner::None,
                checkout: CheckoutState::PrunableRegistration,
                branch,
                branch_tip: None,
                head: entry.head.clone(),
                tracked_changes: 0,
                untracked_files: 0,
                committed: None,
                bytes: Some(0),
                disposition: AuditDisposition::MissingCheckoutMetadata,
                work_state: "unknown",
                pull_requests: Vec::new(),
                removable: false,
                evidence: vec![format!(
                    "Git registers this worktree but its directory is gone{}",
                    entry
                        .prunable_reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default()
                )],
                blocker: Some(
                    "administrative metadata only; pruning it is separate from removing a checkout or branch"
                        .into(),
                ),
                next_action: "git worktree prune --dry-run --verbose, then git worktree prune once the listed entries are the expected ones".into(),
            };
        }
        let checkout = GitRepo::discover(&entry.path).and_then(|checkout| {
            Ok((
                checkout.head_commit()?,
                checkout.tracked_dirty_paths()?.len(),
                checkout.untracked_paths()?.len(),
            ))
        });
        let (head, tracked_changes, untracked_files, committed, disposition) = match checkout {
            Ok((head, tracked, untracked)) => {
                let committed = self.classify_committed(&head, target, landing_cache);
                let disposition = if tracked + untracked > 0 {
                    AuditDisposition::Dirty
                } else {
                    match committed {
                        CommittedWork::InTarget { .. } => AuditDisposition::InTarget,
                        CommittedWork::IntegrationOnly { .. } => AuditDisposition::IntegrationOnly,
                        CommittedWork::RemoteBranchOnly { .. } => {
                            AuditDisposition::RemoteBranchOnly
                        }
                        CommittedWork::WorktreeOnly { .. } => AuditDisposition::WorktreeOnly,
                        CommittedWork::Unknown { .. } => AuditDisposition::UnknownProvenance,
                    }
                };
                (Some(head), tracked, untracked, Some(committed), disposition)
            }
            Err(_) => (None, 0, 0, None, AuditDisposition::UnknownProvenance),
        };
        let mut evidence =
            vec!["Git registers this worktree; no broker session row names it".into()];
        if let Some(committed) = &committed {
            evidence.push(describe_committed(committed, target));
        }
        AuditItem {
            path: Some(path.clone()),
            owner: AuditOwner::None,
            checkout: CheckoutState::Present,
            branch,
            branch_tip: None,
            head,
            tracked_changes,
            untracked_files,
            committed,
            bytes: crate::broker::directory_size_without_following_links(&entry.path).ok(),
            disposition,
            work_state: "unknown",
            pull_requests: Vec::new(),
            removable: false,
            evidence,
            blocker: Some(
                "not owned by a broker session, so broker cleanup never removes it (#257)".into(),
            ),
            next_action: format!(
                "decide by hand: `git -C '{path}' status --short` and `git -C '{path}' log --oneline {}..HEAD`; adopt it with `aethyme broker start --adopt --task \"Resume work\" --short-name \"Resumed work\"` to bring it under broker cleanup",
                short(&target.proof_commit)
            ),
        }
    }
}

//! Auditing the checkout of one session.

use super::*;

impl Broker {
    pub(super) fn audit_session(
        &self,
        session: &Session,
        path: &Path,
        registration: Option<&GitWorktreeInfo>,
        inventory_known: bool,
        plan_item: Option<&CleanupWorktreePlan>,
        landing: &mut AuditLandingContext<'_>,
    ) -> Option<AuditItem> {
        let repo = self.repo_handle();
        let present = path.exists();
        let branch_ref = format!("refs/heads/{}", session.branch);
        let branch_tip = match landing.branch_tips {
            Some(tips) => tips.get(&branch_ref).cloned(),
            None => repo.resolve_ref(&branch_ref),
        };
        let live = !session.status.is_closed();
        if !present && branch_tip.is_none() && !live && registration.is_none() {
            // Nothing on disk, no branch, no registration: the row is history.
            return None;
        }
        let checkout = match (present, registration.is_some() || !inventory_known) {
            (true, true) => CheckoutState::Present,
            (true, false) => CheckoutState::MissingGitMetadata,
            (false, _) => CheckoutState::MissingDirectory,
        };
        let mut evidence = Vec::new();
        let mut head = None;
        let (mut tracked_changes, mut untracked_files) = (0, 0);
        let mut inspection_error = None;
        if checkout == CheckoutState::Present {
            match GitRepo::discover(path).and_then(|checkout| {
                Ok((
                    checkout.head_commit()?,
                    checkout.tracked_dirty_paths()?.len(),
                    checkout.untracked_paths()?.len(),
                ))
            }) {
                Ok((commit, tracked, untracked)) => {
                    head = Some(commit);
                    tracked_changes = tracked;
                    untracked_files = untracked;
                }
                Err(error) => inspection_error = Some(error.to_string()),
            }
        }
        if checkout == CheckoutState::MissingDirectory && registration.is_some() {
            evidence.push("Git still registers the missing directory (prunable)".into());
        }
        if checkout == CheckoutState::MissingGitMetadata {
            // The cleanup plan judges this case from the branch alone (#165):
            // an interrupted removal already deleted part of the tree, so the
            // directory describes nothing. Say so rather than report zero
            // changes as if they had been counted.
            evidence.push(
                "Git no longer registers this directory, so its uncommitted state cannot be read; only the branch is judged".into(),
            );
        }
        let heads: Vec<&str> = head
            .iter()
            .chain(branch_tip.iter())
            .map(String::as_str)
            .collect();
        let committed = self.classify_heads(&heads, landing.target, landing.cache);
        if let Some(committed) = &committed {
            evidence.push(describe_committed(committed, landing.target));
        }
        let plan_eligible = plan_item.is_some_and(CleanupWorktreePlan::eligible);
        if let Some(plan_item) = plan_item {
            evidence.push(format!(
                "cleanup plan: {} -- {}",
                plan_item.disposition.as_str(),
                plan_item.reason
            ));
        }

        let disposition = if live {
            AuditDisposition::Live
        } else if inspection_error.is_some() {
            AuditDisposition::UnknownProvenance
        } else if tracked_changes > 0 || untracked_files > 0 {
            AuditDisposition::Dirty
        } else {
            match &committed {
                Some(CommittedWork::InTarget { .. }) => AuditDisposition::InTarget,
                Some(CommittedWork::IntegrationOnly { .. }) => AuditDisposition::IntegrationOnly,
                Some(CommittedWork::RemoteBranchOnly { .. }) => AuditDisposition::RemoteBranchOnly,
                Some(CommittedWork::WorktreeOnly { .. }) => AuditDisposition::WorktreeOnly,
                Some(CommittedWork::Unknown { .. }) => AuditDisposition::UnknownProvenance,
                None if checkout == CheckoutState::MissingDirectory => {
                    AuditDisposition::MissingCheckoutMetadata
                }
                None => AuditDisposition::UnknownProvenance,
            }
        };
        let removable = plan_eligible
            && matches!(
                disposition,
                AuditDisposition::InTarget
                    | AuditDisposition::IntegrationOnly
                    | AuditDisposition::RemoteBranchOnly
            );
        let id = session.id;
        let (blocker, next_action) = if removable {
            (
                None,
                "remove with the reviewed cleanup apply (see apply_command)".to_string(),
            )
        } else {
            session_blocker(
                session,
                path,
                disposition,
                checkout,
                inspection_error.as_deref(),
                plan_item,
                landing.target,
                (tracked_changes, untracked_files),
                id,
            )
        };
        Some(AuditItem {
            path: Some(session.worktree_path.clone()),
            owner: AuditOwner::Session {
                session_id: id,
                status: session.status.as_str().to_string(),
                origin: session.origin,
            },
            checkout,
            branch: Some(session.branch.clone()),
            branch_tip,
            head,
            tracked_changes,
            untracked_files,
            committed,
            bytes: plan_item.and_then(|item| item.estimated_bytes),
            disposition,
            work_state: "unknown",
            pull_requests: Vec::new(),
            removable,
            evidence,
            blocker,
            next_action,
        })
    }
}

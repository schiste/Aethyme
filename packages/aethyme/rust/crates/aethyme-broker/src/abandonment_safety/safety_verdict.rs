//! The ordered checks that decide whether abandonment is safe.

use super::*;

impl crate::Broker {
    /// The rule of the module documentation. With `tips`, a HEAD or branch
    /// tip that no safe place holds is recorded there instead of ending the
    /// evaluation, so the rest of the rule is read too.
    pub(super) fn abandonment_safety_verdict_deferring(
        &self,
        session: &crate::Session,
        mut tips: Option<&mut TipFindings>,
    ) -> Result<(), UnsafeReason> {
        let repo = self.repo_handle();
        let worktree = std::path::Path::new(&session.worktree_path);
        let checkout_exists = std::fs::symlink_metadata(worktree).is_ok();
        let checkout = if checkout_exists {
            Some(crate::git::GitRepo::discover(worktree).map_err(|_| UnsafeReason::Unreadable)?)
        } else {
            None
        };

        // Cheapest first: marker files, then one stash listing.
        if let Some(checkout) = &checkout
            && !neutered(SafetyCheck::InProgress)
        {
            let git_dir = crate::git::checked_worktree_git_dir(checkout.root())
                .ok()
                .flatten()
                .ok_or_else(|| not_examined("git_dir"))?;
            for marker in [
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "BISECT_LOG",
                "rebase-merge",
                "rebase-apply",
            ] {
                match std::fs::symlink_metadata(git_dir.join(marker)) {
                    Ok(_) => return Err(UnsafeReason::InProgress),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(not_examined("in_progress_marker")),
                }
            }
        }
        if !neutered(SafetyCheck::Stash) {
            let stashes = repo
                .stash_subjects()
                .map_err(|_| not_examined("stash_listing"))?;
            let made_here = [
                format!("WIP on {}:", session.branch),
                format!("On {}:", session.branch),
            ];
            if stashes
                .iter()
                .any(|subject| made_here.iter().any(|prefix| subject.starts_with(prefix)))
            {
                return Err(UnsafeReason::Stash);
            }
        }

        // Every tip contained somewhere it survives a close.
        let head = match &checkout {
            Some(checkout) => Some(
                checkout
                    .head_commit()
                    .map_err(|_| UnsafeReason::Unreadable)?,
            ),
            None => None,
        };
        let branch_tip = repo.resolve_ref(&format!("refs/heads/{}", session.branch));
        let upstream = repo.upstream_default();
        let merged_heads =
            if crate::session_auto_close::PullRequestMerges::read(self.store_ref(), session.id)
                .is_some_and(|merges| merges.all_merged())
            {
                self.store_ref()
                    .merged_pull_request_heads(session.id)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        let mut remote_branch: Option<Option<String>> = None;
        let contains = |ancestor: &str, descendant: &str| {
            ancestor == descendant
                || matches!(repo.is_ancestor_checked(ancestor, descendant), Ok(true))
        };
        let mut contained = |tip: &str| -> Result<bool, UnsafeReason> {
            if neutered(SafetyCheck::DiffBaseNotExempt) && session.diff_base.as_deref() == Some(tip)
            {
                return Ok(true);
            }
            if upstream
                .as_ref()
                .is_some_and(|(_, upstream_tip)| contains(tip, upstream_tip))
                || merged_heads.iter().any(|merged| contains(tip, merged))
            {
                return Ok(true);
            }
            let remote_tip = match &remote_branch {
                Some(known) => known.clone(),
                None => {
                    let observed = if neutered(SafetyCheck::RemoteAsked) {
                        repo.resolve_ref(&format!("refs/remotes/origin/{}", session.branch))
                    } else {
                        let _span = crate::phase_telemetry::span("abandonment_safety_remote");
                        let destination = format!("refs/heads/{}", session.branch);
                        repo.remote_ref_oids("origin", std::slice::from_ref(&destination))
                            .map_err(|_| not_examined("remote_ask"))?
                            .remove(&destination)
                            .flatten()
                    };
                    remote_branch = Some(observed.clone());
                    observed
                }
            };
            Ok(remote_tip.is_some_and(|remote_tip| contains(tip, &remote_tip)))
        };
        if let Some(head) = &head
            && !neutered(SafetyCheck::HeadContained)
            && !contained(head)?
        {
            match tips.as_deref_mut() {
                Some(findings) => findings.head = Some(head.clone()),
                None => return Err(UnsafeReason::HeadNotContained),
            }
        }
        if let Some(branch_tip) = &branch_tip
            && !neutered(SafetyCheck::BranchContained)
            && !contained(branch_tip)?
        {
            match tips {
                Some(findings) => findings.branch = Some(branch_tip.clone()),
                None => return Err(UnsafeReason::BranchNotContained),
            }
        }

        // The working tree last: these walk it.
        if let Some(checkout) = &checkout {
            let (staged, unstaged) = checkout
                .tracked_change_kinds()
                .map_err(|_| not_examined("tracked_changes"))?;
            if staged && !neutered(SafetyCheck::Staged) {
                return Err(UnsafeReason::Staged);
            }
            if unstaged && !neutered(SafetyCheck::Unstaged) {
                return Err(UnsafeReason::Unstaged);
            }
            if !neutered(SafetyCheck::IndexFlags)
                && checkout
                    .has_hidden_index_entries()
                    .map_err(|_| not_examined("index_flags_read"))?
            {
                return Err(not_examined("index_flags_hidden"));
            }
            if !neutered(SafetyCheck::Untracked)
                && checkout
                    .has_untracked_files()
                    .map_err(|_| not_examined("untracked_scan"))?
            {
                return Err(UnsafeReason::Untracked);
            }
        }
        Ok(())
    }
}

//! Recreating a checkout from its snapshot or branch.

use super::*;

impl Broker {
    /// Bring a checkout retired after a snapshot back: the session branch
    /// (or, when it is gone, the snapshot's HEAD) checked out at `path`,
    /// then `git stash apply --index` of the snapshot's working-tree commit,
    /// verified against the recorded `working_tree_hash` when the base did
    /// not move. A restore that conflicts or does not verify leaves the
    /// checkout as it is, reports why in the reuse output, and keeps the
    /// snapshot ref; the archive restore keeps priority for sessions retired
    /// before snapshots.
    pub(in super::super) fn recreate_checkout_from_snapshot(
        &self,
        session: &Session,
        path: &Path,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let snapshot_ref = super::super::snapshot::snapshot_ref(session.id);
        let branch_ref = format!("refs/heads/{}", session.branch);
        let branch_exists = self.repo_handle().resolve_ref(&branch_ref).is_some();
        let recorded = super::super::snapshot::snapshot_head_of(self.main_root(), session.id);
        let off_branch = branch_exists
            && recorded.as_ref().is_some_and(|(head, unborn)| {
                !*unborn
                    && !self
                        .repo_handle()
                        .is_ancestor_checked(head, &branch_ref)
                        .unwrap_or(false)
            });
        // `HEAD` is what an adopted session on a detached checkout recorded.
        let detached = session.branch == "HEAD";
        let branch_recreated = !branch_exists && !detached;
        let created_branch = branch_recreated.then(|| session.branch.clone());
        // The new branch (or detached HEAD) the saved commits sit on when the
        // session branch does not contain them.
        let mut restored_branch = None;
        if branch_recreated || off_branch || detached {
            let (head, _) = recorded
                .clone()
                .ok_or("the snapshot names no HEAD to recreate the checkout at")?;
            let mut args = vec!["worktree".to_string(), "add".to_string()];
            if detached {
                args.push("--detach".into());
            } else if branch_recreated {
                args.extend(["-b".into(), session.branch.clone()]);
            } else {
                let name = format!("{}-restored", session.branch);
                if self
                    .repo_handle()
                    .resolve_ref(&format!("refs/heads/{name}"))
                    .is_none()
                {
                    args.extend(["-b".into(), name.clone()]);
                    restored_branch = Some(name);
                } else {
                    args.push("--detach".into());
                }
            }
            let mut command = crate::git::git_command();
            command
                .args(&args)
                .arg(path)
                .arg(&head)
                .current_dir(self.main_root());
            match crate::bounded_output::output_limited(
                &mut command,
                crate::git::git_timeout(),
                1024 * 1024,
            ) {
                Ok(crate::bounded_output::LimitedOutput::Completed(output))
                    if output.status.success() => {}
                Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
                    return Err(format!(
                        "cannot recreate the retired checkout: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ));
                }
                Ok(_) => return Err("cannot recreate the retired checkout in time".into()),
                Err(error) => return Err(format!("cannot recreate the retired checkout: {error}")),
            }
        } else {
            self.recreate_checkout_from_branch(session, path)?;
        }
        let recorded_head = recorded.as_ref().map(|(head, _)| head.clone());
        let restored = restore_snapshot_into(
            path,
            session.id,
            std::time::Instant::now() + super::super::snapshot::SNAPSHOT_BUDGET,
        );
        let (status, conflicted, base_moved) = match restored {
            Ok(report) => (
                if report.base_moved {
                    "base_moved"
                } else {
                    "restored"
                },
                Vec::new(),
                report.base_moved,
            ),
            Err(super::super::snapshot::RestoreError::Conflicted { paths }) => {
                let head_now = GitRepo::discover(path)
                    .ok()
                    .and_then(|checkout| checkout.head_commit().ok());
                (
                    "snapshot_restore_conflicted",
                    paths,
                    head_now != recorded_head,
                )
            }
            Err(super::super::snapshot::RestoreError::VerifyFailed { .. }) => {
                ("snapshot_restore_verify_failed", Vec::new(), false)
            }
            Err(_) => ("snapshot_restore_failed", Vec::new(), false),
        };
        crate::phase_telemetry::add(
            "checkout_retirement_restored_from_snapshot",
            started.elapsed(),
        );
        let next_action = self.flag_restored_dependencies(path, session.id);
        LAST_CHECKOUT_RESTORE.with(|cell| {
            let mut report = CheckoutRestored::new_from_snapshot(
                path,
                &snapshot_ref,
                &session.branch,
                branch_recreated,
                SnapshotRestore {
                    status,
                    base_moved,
                    off_branch,
                    next_action: snapshot_next_action(
                        status,
                        path,
                        &snapshot_ref,
                        &session.branch,
                        recorded_head.as_deref(),
                        base_moved,
                        off_branch,
                        restored_branch.as_deref(),
                    ),
                    conflicted,
                    created_branch: created_branch.or_else(|| restored_branch.clone()),
                },
            );
            report.next_action = next_action;
            *cell.borrow_mut() = Some(report);
        });
        Ok(())
    }

    /// Check the session branch out at `path` again.
    pub(super) fn recreate_checkout_from_branch(
        &self,
        session: &Session,
        path: &Path,
    ) -> Result<(), String> {
        let mut command = crate::git::git_command();
        command
            .args(["worktree", "add"])
            .arg(path)
            .arg(&session.branch)
            .current_dir(self.main_root());
        match crate::bounded_output::output_limited(
            &mut command,
            crate::git::git_timeout(),
            1024 * 1024,
        ) {
            Ok(crate::bounded_output::LimitedOutput::Completed(output))
                if output.status.success() =>
            {
                crate::phase_telemetry::add(
                    "checkout_retirement_recreated_for_reuse",
                    std::time::Duration::ZERO,
                );
                Ok(())
            }
            Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
                "cannot recreate the retired checkout: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Ok(_) => Err("cannot recreate the retired checkout in time".into()),
            Err(error) => Err(format!("cannot recreate the retired checkout: {error}")),
        }
    }
}

//! Recreating a parked checkout from its branch.

use super::*;

impl Broker {
    pub(super) fn recreate_parked_checkout(
        &self,
        session: &Session,
        parked: &ParkedCheckout,
    ) -> Result<ParkRestore, String> {
        let path = PathBuf::from(&parked.path);
        let repo = self.repo_handle();
        if std::fs::symlink_metadata(&path).is_ok() {
            return self.accept_existing_checkout(parked, &path);
        }
        // A park that held unsaved work comes back from its snapshot.
        if parked.snapshot.is_some() {
            return self.recreate_parked_checkout_from_snapshot(session, parked, &path);
        }
        let main_root = self.main_root();
        let path_text = path.to_string_lossy().into_owned();
        let local = format!("refs/heads/{}", parked.branch);
        let tracking = format!("refs/remotes/origin/{}", parked.branch);
        // A registration left for the missing folder (the move renamed it but
        // its deregistration failed) would refuse the add. Only that one
        // entry is removed (never `add --force`, which would also override a
        // branch checked out in another worktree).
        let stale_registration = repo
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, &path)))
            .unwrap_or(false);
        if stale_registration {
            crate::phase_telemetry::add("checkout_park_restore_stale_registration", Duration::ZERO);
        }
        let mut add = vec!["worktree".to_string(), "add".to_string()];
        // The branch is created by the restore for the last two sources.
        let (source, created_branch, command): (&'static str, bool, Vec<String>) = if repo
            .resolve_ref(&local)
            .is_some()
        {
            add.extend([path_text, parked.branch.clone()]);
            ("the local branch", false, add)
        } else if repo.resolve_ref(&tracking).is_some() {
            add.extend([
                "-b".into(),
                parked.branch.clone(),
                path_text,
                format!("origin/{}", parked.branch),
            ]);
            ("the remote branch", true, add)
        } else if repo.resolve_ref(&parked.head).is_some() {
            add.extend([
                "-b".into(),
                parked.branch.clone(),
                path_text,
                parked.head.clone(),
            ]);
            ("the recorded commit", true, add)
        } else {
            return Err(format!(
                "cannot restore the parked checkout: branch {} is gone locally and on its remote-tracking ref, and commit {} is not in this repository (fetch it with `git fetch origin {}`)",
                parked.branch, parked.head, parked.branch
            ));
        };
        if stale_registration {
            self.repo
                .worktree_remove_registered(&path, true)
                .map_err(|error| {
                    format!(
                        "cannot restore the parked checkout: the registration left for the missing folder could not be removed ({error})"
                    )
                })?;
        }
        let arguments = command.iter().map(String::as_str).collect::<Vec<_>>();
        super::super::retire::run_git_text(main_root, &arguments)
            .map_err(|error| format!("cannot restore the parked checkout: {error}"))?;
        let head = crate::git::GitRepo::discover(&path)
            .map_err(|error| error.to_string())
            .and_then(|checkout| checkout.head_commit().map_err(|error| error.to_string()));
        let verified = match &head {
            Ok(head) if *head == parked.head => true,
            // Work added to the branch since is fine: the parked commit is
            // part of it.
            Ok(head) => {
                let moved = matches!(repo.is_ancestor_checked(&parked.head, head), Ok(true));
                if moved {
                    crate::phase_telemetry::add("checkout_park_restore_head_moved", Duration::ZERO);
                }
                moved
            }
            Err(_) => false,
        };
        if !verified {
            // What the restore made goes again: the checkout and, when the
            // restore created it, the branch (a branch left at the wrong
            // commit would make every later restore fail).
            let mut left_behind = String::new();
            if let Err(error) = self.repo.worktree_remove_registered(&path, true) {
                crate::phase_telemetry::add("checkout_park_restore_cleanup_failed", Duration::ZERO);
                left_behind.push_str(&format!(
                    "; the checkout it made could not be removed ({error})"
                ));
            }
            if created_branch && !neutered(ParkCheck::BranchCleanup) {
                match super::super::retire::run_git_text(
                    main_root,
                    &["branch", "-D", &parked.branch],
                ) {
                    Ok(_) => crate::phase_telemetry::add(
                        "checkout_park_restore_branch_removed",
                        Duration::ZERO,
                    ),
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_park_restore_cleanup_failed",
                            Duration::ZERO,
                        );
                        left_behind.push_str(&format!(
                            "; the branch it created could not be removed ({error})"
                        ));
                    }
                }
            }
            return Err(format!(
                "cannot restore the parked checkout: it came back at {} instead of {}{left_behind}",
                head.unwrap_or_else(|error| format!("an unreadable HEAD ({error})")),
                parked.head
            ));
        }
        Ok(ParkRestore {
            head: head.unwrap_or_default(),
            next_action: self.flag_restored_dependencies(&path, session.id),
            path,
            source,
            snapshot: None,
        })
    }
}

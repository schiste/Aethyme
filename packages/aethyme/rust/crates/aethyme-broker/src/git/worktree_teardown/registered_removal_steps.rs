//! The removal of one registered worktree, checks and all.

use super::*;

impl GitRepo {
    pub(super) fn worktree_remove_registered_internal(
        &self,
        worktree: &Path,
        force: bool,
        jj_workspace_name: Option<&str>,
        forget_jj_workspace: bool,
    ) -> Result<(), GitError> {
        // Whatever judged this checkout removable ran on this process's Git;
        // a deletion never rests on a cached verdict about that Git.
        ensure_fresh_git_verdict()?;
        self.refuse_if_start_in_progress(worktree)?;
        // Environments are destroyed before their worktree goes: their
        // destroy hooks usually live in it (#1211). A worktree whose
        // environments could not be destroyed is kept, with the reason.
        let environments = crate::phase_telemetry::span("worktree_remove_environments");
        if let Err(reason) = crate::environments::lifecycle::destroy_for_worktree(worktree) {
            return Err(GitError::Git {
                args: format!("worktree remove {}", worktree.display()),
                stderr: reason,
            });
        }
        drop(environments);
        let vcs_backend =
            crate::vcs::VcsBackend::detect(&self.root).map_err(|stderr| GitError::Git {
                args: "resolve VCS backend before worktree removal".into(),
                stderr,
            })?;
        if vcs_backend == crate::vcs::VcsBackend::JjColocated && worktree.join(".jj").exists() {
            if !force {
                let checkout = GitRepo::discover(worktree)?;
                let git_head = checkout.head_commit()?;
                let jj_diff =
                    crate::vcs::working_copy_changes(worktree, &git_head).map_err(|stderr| {
                        GitError::Git {
                            args: "check JJ working-copy changes before removal".into(),
                            stderr,
                        }
                    })?;
                let dirty = checkout.dirty_paths()?;
                if !jj_diff.trim().is_empty() || !dirty.is_empty() {
                    return Err(GitError::Git {
                        args: format!("worktree remove {}", worktree.display()),
                        stderr: format!(
                            "worktree has uncommitted Git or JJ changes; preserve or explicitly discard them before removal{}",
                            if dirty.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    " ({})",
                                    dirty.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                                )
                            }
                        ),
                    });
                }
            }
            let registration_error = |()| GitError::Git {
                args: format!("inspect worktree lock {}", worktree.display()),
                stderr: "could not verify the exact Git worktree registration and lock".into(),
            };
            let admin = self
                .registered_worktree_admin(worktree)
                .map_err(registration_error)?;
            let lock_reason = Self::read_registration_lock(&admin).map_err(registration_error)?;
            if let Some(reason) = lock_reason.as_deref()
                && reason != BROKER_WORKTREE_LOCK_REASON
            {
                return Err(GitError::Git {
                    args: format!("worktree remove {}", worktree.display()),
                    stderr: format!("worktree is locked: {reason}"),
                });
            }
            if lock_reason.as_deref() == Some(BROKER_WORKTREE_LOCK_REASON) {
                run_git(
                    &self.root,
                    &["worktree", "unlock", worktree.to_str().unwrap_or_default()],
                )?;
            }
            if forget_jj_workspace {
                let remove_error = |stderr| GitError::Git {
                    args: format!("remove forgotten JJ worktree {}", worktree.display()),
                    stderr,
                };
                let pinned = crate::gc::PinnedTreeRemoval::open(worktree)
                    .map_err(|error| remove_error(error.to_string()))?;
                let worktree_pointer = worktree.join(".git");
                let registered_pointer =
                    fs::read(&worktree_pointer).map_err(|error| GitError::Git {
                        args: format!("read worktree registration {}", worktree_pointer.display()),
                        stderr: error.to_string(),
                    })?;
                let name = jj_workspace_name
                    .map(str::to_owned)
                    .or_else(|| crate::vcs::workspace_name(worktree))
                    .ok_or_else(|| GitError::Git {
                        args: format!("jj workspace forget {}", worktree.display()),
                        stderr: "workspace path has no UTF-8 name".into(),
                    })?;
                // A failed forget never keeps the checkout: Git removes it
                // below, and the orphan lane forgets the workspace later.
                if let Err(error) =
                    crate::vcs::VcsBackend::JjColocated.forget_workspace(&self.root, &name)
                {
                    crate::vcs::record_forget_failure(
                        &self.root,
                        &worktree.display().to_string(),
                        &error,
                    );
                }
                // Modern JJ also unregisters the Git worktree when it
                // forgets a colocated workspace. It may delete the checkout's
                // .git file too. Never remove a checkout re-registered since
                // the forget, or a replacement for the directory we pinned.
                if fs::symlink_metadata(&admin)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                {
                    let pointer_preserved = match fs::symlink_metadata(&worktree_pointer) {
                        Ok(metadata) if metadata.is_file() => fs::read(&worktree_pointer)
                            .is_ok_and(|pointer| pointer == registered_pointer),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                        _ => false,
                    };
                    if !pointer_preserved {
                        return Err(remove_error(
                            "the checkout changed after JJ unregistered it; preserved it".into(),
                        ));
                    }
                    let _span = crate::phase_telemetry::span("jj_workspace_remove");
                    return match pinned.remove_with_observed_file_bytes(None, None) {
                        Ok((crate::gc::TreeRemoval::Complete, _)) => Ok(()),
                        Ok((crate::gc::TreeRemoval::Interrupted, _)) => {
                            Err(remove_error("the checkout remains".into()))
                        }
                        Err(error) => Err(remove_error(error.source.to_string())),
                    };
                }
            }
            // Let Git remove this exact linked worktree so its admin
            // registration cannot become stale. Broker-owned JJ workspaces
            // were forgotten above; adopted ones keep their JJ metadata.
            // The JJ and Git dirty checks above have already decided whether
            // removal is allowed.
            let path = worktree.to_str().unwrap_or_default();
            let args: Vec<&str> = if force {
                vec!["worktree", "remove", "--force", path]
            } else {
                vec!["worktree", "remove", path]
            };
            run_git(&self.root, &args)?;
            if worktree.exists() {
                return Err(GitError::Git {
                    args: format!("remove JJ worktree {}", worktree.display()),
                    stderr: "Git reported success but the worktree directory remains".into(),
                });
            }
            return Ok(());
        }
        // A locked worktree refuses removal. Release only the lock the broker
        // itself placed on a removable root; a lock someone else set is their
        // protection, and the removal must keep failing on it.
        if self.worktree_lock_reason(worktree).as_deref() == Some(BROKER_WORKTREE_LOCK_REASON) {
            // The removal below cannot succeed on a locked worktree, so a
            // failed unlock is the error to report, not a detail to drop.
            run_git(
                &self.root,
                &["worktree", "unlock", worktree.to_str().unwrap_or_default()],
            )?;
        }
        let path = worktree.to_str().unwrap_or_default();
        let args: Vec<&str> = if force {
            vec!["worktree", "remove", "--force", path]
        } else {
            vec!["worktree", "remove", path]
        };
        let _span = crate::phase_telemetry::span("git_worktree_remove");
        run_git(&self.root, &args)?;
        Ok(())
    }
}

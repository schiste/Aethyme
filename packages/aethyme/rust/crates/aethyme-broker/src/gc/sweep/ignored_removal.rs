//! Reclaiming ignored directories under claims.

use super::*;

impl Broker {
    /// Reclaim build caches from long-idle closed worktrees without operator
    /// confirmation. Every autonomous scope is closed-session-only: an open
    /// session can have a build process that outlives its agent, and shallow
    /// directory timestamps cannot prove that a deeply nested cache is idle.
    /// The reviewed `gc reclaim` lane remains available for open-session
    /// caches.
    ///
    /// Deliberately avoids [`Broker::cleanup_plan`]: sizing every retained
    /// worktree is a full stat walk over tens of gigabytes, far too expensive
    /// for a path that runs on every broker open. Discovery here is a bounded
    /// `read_dir` scan and sizes are never computed; the operator-invoked
    /// `gc plan` remains the surface that reports bytes.
    ///
    /// The budget bounds the work, not the number of directories attempted.
    /// A single `target/` can hold several gigabytes and take minutes to
    /// unlink, so removal stops at the deadline and records each in-progress
    /// path before unlinking. Later passes resume those exact paths and rotate
    /// the session cursor past incomplete worktrees so a wide or blocked
    /// checkout cannot starve the rest of the backlog (#222).
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep cleanup evidence, queue state and output accumulators explicit at this private boundary"
    )]
    pub(in super::super) fn reclaim_ignored_directory_roots_under_claims(
        &mut self,
        root: &Path,
        expected_cohort: Option<&crate::auto_cleanup::ClosedArtifactCheckoutCohort>,
        candidates: &BTreeSet<PathBuf>,
        namespace: &str,
        queued_paths: &mut Vec<String>,
        queue_valid: &mut bool,
        cleanup_policy: &crate::AutoCleanupPolicy,
        deadline: Instant,
        blocked: &mut Vec<BlockedInterruptedPath>,
        removed: &mut Vec<String>,
    ) -> Result<ArtifactSweepRemovalProgress, BrokerOpError> {
        if candidates.is_empty() {
            return Ok(ArtifactSweepRemovalProgress::no_work(true));
        }
        if crate::git::ensure_fresh_git_verdict().is_err() {
            blocked.extend(candidates.iter().map(|path| BlockedInterruptedPath {
                path: Some(path.to_string_lossy().into_owned()),
                reason: "git_verdict_unconfirmed",
            }));
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let Some(expected_cohort) = expected_cohort else {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "closed_checkout_cohort_unavailable",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        };
        let owner_session_id = expected_cohort.owner_session_id();
        let _lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
            Ok(Some(claim)) => claim,
            Ok(None) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "worktree_lifecycle_contended",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
            Err(_) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "worktree_lifecycle_unavailable",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
        };
        if check_deadline(Some(deadline)) {
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        if crate::AutoCleanupPolicy::load(self.main_root())
            .ok()
            .as_ref()
            != Some(cleanup_policy)
            || !ignored_directory_sweep_policy_allows_checkout(cleanup_policy, root)
        {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_policy_changed",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }

        let artifact_use_reclaimer =
            match crate::file_lock::artifact_use::try_artifact_use_reclaimer(self.main_root(), root)
            {
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reclaimer)) => {
                    reclaimer
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(block)) => {
                    let reason = match block {
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                            "artifact_use_contended"
                        }
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                            ..
                        } => "artifact_use_unknown_producer",
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                            "artifact_use_protocol_unavailable"
                        }
                    };
                    for path in candidates {
                        blocked.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                    }
                    return Ok(ArtifactSweepRemovalProgress::no_work(false));
                }
                Err(_) => {
                    for path in candidates {
                        blocked.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason: "artifact_use_inventory_unavailable",
                        });
                    }
                    return Ok(ArtifactSweepRemovalProgress::no_work(false));
                }
            };
        if check_deadline(Some(deadline)) {
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let current_cohort =
            self.closed_artifact_checkout_cohort_snapshot(owner_session_id, root, Some(deadline))?;
        if current_cohort.as_ref() != Some(expected_cohort) {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "closed_checkout_cohort_changed",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        if self
            .refuse_live_checkout_until(owner_session_id, root, deadline)
            .is_err()
        {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "live_checkout_or_alias_detected",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let checkout_result = {
            let _git_deadline = crate::git::limit_git_until(deadline);
            GitRepo::discover(root)
        };
        let checkout = match checkout_result {
            Ok(checkout) => checkout,
            Err(_) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_git_discovery_unavailable",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
        };

        let _artifact_use_reclaimer = artifact_use_reclaimer;
        let mut entries_reclaimed = 0usize;
        let mut observed_logical_file_bytes = 0u64;
        let mut bytes_accounting_complete = true;
        let mut complete = true;
        for path in candidates {
            if check_deadline(Some(deadline)) {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "removal_budget_expired_before_admission",
                });
                complete = false;
                break;
            }
            let Some(relative) = repo_relative(root, path) else {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "path_not_repository_relative",
                });
                complete = false;
                continue;
            };
            let current_policy = crate::AutoCleanupPolicy::load(self.main_root()).ok();
            if current_policy.as_ref() != Some(cleanup_policy)
                || !ignored_directory_sweep_policy_allows_checkout(cleanup_policy, root)
            {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_policy_changed",
                });
                complete = false;
                continue;
            }
            let current_entries = {
                let _git_deadline = crate::git::limit_git_until(deadline);
                checkout.ignored_paths_readonly_until(deadline)
            };
            let current_entries = match current_entries {
                Ok(entries) => entries,
                Err(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_listing_unavailable",
                    });
                    complete = false;
                    continue;
                }
            };
            if !ignored_listing_has_directory_root(&current_entries, &relative) {
                // A lost ignore match, protected path, symlink, or changed
                // root shape revokes this plan. Keep both data and a typed
                // queue witness for later review/revalidation.
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_not_currently_opaque",
                });
                complete = false;
                continue;
            }
            match std::fs::symlink_metadata(path) {
                Ok(metadata)
                    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_root_replaced",
                    });
                    complete = false;
                    continue;
                }
                Err(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_metadata_unavailable",
                    });
                    complete = false;
                    continue;
                }
            }
            if !*queue_valid {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_queue_unavailable",
                });
                complete = false;
                continue;
            }
            let path_key = path.to_string_lossy().into_owned();
            let resuming = queued_paths.iter().any(|queued| queued == &path_key);
            if !resuming {
                let mut updated_paths = queued_paths.clone();
                updated_paths.push(path_key.clone());
                if encode_interrupted_ignored_directories(&updated_paths).is_none()
                    || !persist_interrupted_ignored_directories(
                        self.store(),
                        namespace,
                        &updated_paths,
                    )?
                {
                    *queue_valid = false;
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path_key),
                        reason: "ignored_directory_queue_update_unavailable",
                    });
                    complete = false;
                    continue;
                }
                *queued_paths = updated_paths;
            }
            let removal_result = {
                let mut final_revalidation_complete = false;
                let mut before_mutation = || {
                    #[cfg(test)]
                    tests::before_gc_artifact_removal_mutation(path)?;
                    if final_revalidation_complete {
                        return Ok(());
                    }
                    let policy_current = crate::AutoCleanupPolicy::load(self.main_root())
                        .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if &policy_current != cleanup_policy
                        || !ignored_directory_sweep_policy_allows_checkout(&policy_current, root)
                    {
                        return Err(std::io::Error::other(
                            "ignored-directory cleanup policy changed before unlink",
                        ));
                    }
                    let current_checkout = {
                        let _git_deadline = crate::git::limit_git_until(deadline);
                        GitRepo::discover(root)
                    }
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if !expected_cohort.matches_checkout_instance(&current_checkout) {
                        return Err(std::io::Error::other(
                            "closed checkout root identity changed before unlink",
                        ));
                    }
                    let current_entries = {
                        let _git_deadline = crate::git::limit_git_until(deadline);
                        current_checkout.ignored_paths_readonly_until(deadline)
                    }
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if !ignored_listing_has_directory_root(&current_entries, &relative) {
                        return Err(std::io::Error::other(
                            "ignored directory is no longer a current opaque Git directory",
                        ));
                    }
                    match std::fs::symlink_metadata(path) {
                        Ok(metadata)
                            if metadata.file_type().is_dir()
                                && !metadata.file_type().is_symlink() => {}
                        _ => {
                            return Err(std::io::Error::other(
                                "ignored directory root changed before unlink",
                            ));
                        }
                    }
                    final_revalidation_complete = true;
                    Ok(())
                };
                remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                    path,
                    None,
                    Some(deadline),
                    &mut before_mutation,
                )
            };
            match removal_result {
                Ok((TreeRemoval::Complete, count, bytes)) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(count);
                    observed_logical_file_bytes = observed_logical_file_bytes.saturating_add(bytes);
                    let mut updated_paths = queued_paths.clone();
                    updated_paths.retain(|queued| queued != &path_key);
                    match persist_interrupted_ignored_directories(
                        self.store(),
                        namespace,
                        &updated_paths,
                    ) {
                        Ok(true) => {
                            *queued_paths = updated_paths;
                            removed.push(path_key);
                        }
                        Ok(false) => {
                            *queue_valid = false;
                            blocked.push(BlockedInterruptedPath {
                                path: Some(path_key),
                                reason: "ignored_directory_queue_update_unavailable",
                            });
                            complete = false;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Ok((TreeRemoval::Interrupted, count, bytes)) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(count);
                    observed_logical_file_bytes = observed_logical_file_bytes.saturating_add(bytes);
                    complete = false;
                    // Another repository's worker is deleting: end the pass
                    // rather than wait again for each remaining directory.
                    if unattended_pacing::host_deleter_busy_this_pass() {
                        break;
                    }
                }
                Err(error) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(error.entries_reclaimed);
                    bytes_accounting_complete = false;
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path_key),
                        reason: "ignored_directory_removal_unavailable",
                    });
                    complete = false;
                }
            }
        }
        Ok(ArtifactSweepRemovalProgress {
            entries_reclaimed,
            observed_logical_file_bytes,
            bytes_accounting_complete,
            complete,
        })
    }
}

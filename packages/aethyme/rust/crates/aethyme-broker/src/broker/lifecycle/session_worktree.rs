//! Creating the worktree of a new session.

use super::*;

impl Broker {
    /// Sparse checkout is an explicit repository-configured opt-in. Validate
    /// its roots against the selected commit's Git tree (without following
    /// working-tree symlinks), then add explicit lease paths so every claimed
    /// source is present in a newly allocated session checkout.
    fn sparse_paths_for_new_session(
        &self,
        base: &str,
        planned_paths: &[String],
        config: Result<Option<crate::worktree_location::WorktreeLocationConfig>, String>,
    ) -> (Vec<String>, Option<String>) {
        let settings = match config {
            Ok(Some(settings)) => settings,
            Ok(None) => return (Vec::new(), None),
            Err(error) => {
                return (
                    Vec::new(),
                    Some(format!("[worktrees] configuration is invalid: {error}")),
                );
            }
        };
        if settings.sparse_paths.is_empty() {
            return (Vec::new(), None);
        }
        for path in &settings.sparse_paths {
            match self.repo.commit_has_directory(base, path) {
                Ok(true) => {}
                Ok(false) => {
                    return (
                        Vec::new(),
                        Some(format!(
                            "configured sparse directory {path:?} is not a tracked directory in base {base}"
                        )),
                    );
                }
                Err(error) => {
                    return (
                        Vec::new(),
                        Some(format!(
                            "could not verify configured sparse directory {path:?} in base {base}: {error}"
                        )),
                    );
                }
            }
        }

        let mut paths = settings.sparse_paths;
        for planned in planned_paths {
            let directory = if planned.ends_with('/') {
                let directory = planned.trim_end_matches('/');
                (!directory.is_empty()).then_some(directory)
            } else {
                planned.rsplit_once('/').map(|(parent, _)| parent)
            };
            if let Some(directory) = directory {
                paths.push(directory.to_string());
            }
        }
        paths.sort();
        paths.dedup();
        (paths, None)
    }

    pub(super) fn create_session_worktree(
        &mut self,
        task: &str,
        short_name: Option<&str>,
        explicit_base: Option<&str>,
        planned_paths: &[String],
    ) -> Result<CreatedSessionWorktree, BrokerOpError> {
        let mut phase_timings_ms = std::collections::BTreeMap::new();
        let vcs_backend = crate::vcs::VcsBackend::detect(&self.main_root).map_err(|reason| {
            BrokerOpError::WorktreeRootUnavailable {
                path: self.main_root.clone(),
                reason,
            }
        })?;
        if vcs_backend == crate::vcs::VcsBackend::JjColocated {
            let _span = crate::phase_telemetry::span("jj_colocated_initialize");
            vcs_backend
                .ensure_colocated(&self.main_root)
                .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                    path: self.main_root.clone(),
                    reason,
                })?;
        }
        let refresh = timed_start_phase(&mut phase_timings_ms, "upstream_fetch", || {
            self.refresh_default_branch_before_start()
        });
        refresh.require_fresh_implicit_base(explicit_base)?;
        // Allocation needs a fresh base, not integration maintenance. In
        // verify-only mode selection below already uses the fetched default.
        // Reconciling here reads historical promotions and can wait on an
        // unrelated writer; submit and sync refresh integration themselves.
        // Base selection and sparse planning use the same configuration read
        // after the fetch. Checkout admission below makes its own observations
        // under the lifecycle claim.
        let default = self.repo.upstream_default_checked();
        let config = crate::merge::repository_config_from_default_observation(&self.repo, &default);
        let text = config
            .as_ref()
            .ok()
            .and_then(|source| source.as_ref())
            .map(|(text, _)| text.as_str());
        let (selected_promote, _) = crate::merge::PromoteConfig::from_text(text);
        let mut start_base = timed_start_phase(&mut phase_timings_ms, "base_selection", || {
            let upstream = default.unwrap_or_else(|_| self.repo.upstream_default());
            self.select_session_start_base_from_upstream(explicit_base, &selected_promote, upstream)
        })?;
        refresh.record(&mut start_base);
        let worktrees = match config {
            Ok(Some((text, _))) => {
                crate::worktree_location::WorktreeLocationConfig::from_config_text(&text)
            }
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        };
        // The sparse plan reads only the selected base commit's tree, never
        // the checkout pool, so it needs no claim.
        let (sparse_paths, sparse_plan_fallback) =
            self.sparse_paths_for_new_session(&start_base.commit, planned_paths, worktrees);
        // A JJ workspace always holds every file, and JJ's own sparse patterns
        // would leave Git reporting the rest as deleted. A sparse checkout is
        // therefore a plain Git worktree; sync, push and cleanup choose by the
        // checkout's own `.jj`, not by the repository's backend.
        let vcs_backend = if sparse_paths.is_empty() {
            vcs_backend
        } else {
            crate::vcs::VcsBackend::GitOnly
        };
        // Refresh may wait on another process or a remote. Acquire the
        // repository lifecycle claim only after that work. Root preparation
        // writes the marker and build defaults, so it belongs under the same
        // claim as storage's empty-root removal; otherwise a confirmed sweep
        // could delete a root prepared before this final claim.
        //
        // The claim covers only repository-wide decisions: the checkout
        // limit, root preparation, reaping dead start reservations, choosing
        // the unique slug/branch/path and recording this start's reservation
        // (see `crate::start_reservation` for the invariants). `git worktree
        // add`, contract and witness capture and registration then run under
        // the reservation alone.
        let mut lifecycle_claim =
            timed_start_phase(&mut phase_timings_ms, "lifecycle_lock_wait", || {
                self.claim_worktree_lifecycle()
            })?;
        let mut reserve_hold_started = std::time::Instant::now();
        // Reap first, so a dead start's reservation counts against neither
        // the checkout limit nor the free-space reserve below.
        let reap = timed_start_phase(&mut phase_timings_ms, "start_reservation_reap", || {
            self.reap_stale_start_reservations()
        });
        let full = timed_start_phase(&mut phase_timings_ms, "checkout_count", || {
            self.worktree_checkout_limit()
        })?;
        if full.is_some() {
            // GC takes its own lock before the lifecycle lock. Release ours
            // before asking the existing proof-based cleanup to make room,
            // then reacquire it and count again before allocating anything.
            drop(lifecycle_claim);
            // Removal only, with a real budget: retirement frees no slot now,
            // and a maintenance pass holding the GC lock is waited for briefly
            // instead of refusing at once.
            let cleanup =
                timed_start_phase(&mut phase_timings_ms, "checkout_capacity_cleanup", || {
                    // This start makes room for its own waiting user, so its
                    // nonblocking lifecycle claims do not yield to queued
                    // waiters the way the background worker's do.
                    let _foreground = crate::file_lock::ForegroundLifecycleTryClaim::enter();
                    self.auto_cleanup_for_checkout_capacity(
                        CHECKOUT_CAPACITY_LOCK_WAIT,
                        CHECKOUT_CAPACITY_CLEANUP_BUDGET,
                        None,
                        false,
                        crate::auto_cleanup::RemovalSelection::Probe,
                    )
                });
            let cleanup_report = match cleanup {
                Ok(report) => report,
                Err(error) => {
                    crate::warn_unrecorded("recover checkout capacity", Err::<(), _>(error));
                    None
                }
            };
            lifecycle_claim = timed_start_phase(
                &mut phase_timings_ms,
                "lifecycle_lock_wait_after_cleanup",
                || self.claim_worktree_lifecycle(),
            )?;
            reserve_hold_started = std::time::Instant::now();
            if let Some((count, maximum)) = self.worktree_checkout_limit()? {
                let detail =
                    crate::auto_cleanup::checkout_capacity_refusal_detail(cleanup_report.as_ref());
                return Err(BrokerOpError::WorktreeRootUnavailable {
                    path: self.main_root.clone(),
                    reason: format!(
                        "linked checkout limit reached ({count}/{maximum}); no checkout was allocated; {detail}. Reuse an existing worktree with broker start --reuse <worktree>, finish delivered sessions, or inspect broker gc plan. Configure [worktrees].max_checkouts to change the limit; explicit zero disables it"
                    ),
                });
            }
        }
        let mut placement = timed_start_phase(&mut phase_timings_ms, "worktree_root", || {
            self.prepare_broker_worktree_root()
        })?;
        let admission = timed_start_phase(&mut phase_timings_ms, "storage_admission", || {
            self.preflight_session_checkout_storage(&placement)
        });
        if let Err(refusal) = admission {
            // Below the reserve: release the claim, strip regenerable
            // directories out of closed checkouts (each checkout's renames
            // under its own short claim, without yielding to queued
            // waiters, since a user waits on this start) and let the deleter
            // run unpaced outside any claim, within one bound; then take the
            // claim again, prepare the root again and ask again. Still
            // short, the refusal says what is left.
            drop(lifecycle_claim);
            let relief =
                timed_start_phase(&mut phase_timings_ms, "storage_pressure_relief", || {
                    let _foreground = crate::file_lock::ForegroundLifecycleTryClaim::enter();
                    self.strip_closed_checkouts_under_pressure(STORAGE_PRESSURE_STRIP_BUDGET)
                });
            phase_timings_ms.insert("storage_pressure_strip".into(), relief.strip_ms);
            phase_timings_ms.insert("storage_pressure_drain".into(), relief.drain_ms);
            lifecycle_claim = timed_start_phase(
                &mut phase_timings_ms,
                "lifecycle_lock_wait_after_strip",
                || self.claim_worktree_lifecycle(),
            )?;
            reserve_hold_started = std::time::Instant::now();
            placement =
                timed_start_phase(&mut phase_timings_ms, "worktree_root_after_strip", || {
                    self.prepare_broker_worktree_root()
                })?;
            let readmission = timed_start_phase(
                &mut phase_timings_ms,
                "storage_admission_after_strip",
                || self.preflight_session_checkout_storage(&placement),
            );
            if readmission.is_err() {
                return Err(storage_pressure_refusal(
                    refusal,
                    &relief.report,
                    relief.freed,
                ));
            }
        }
        // Choose the unique branch and destination and reserve both. Nothing
        // after the reservation can fail while the wide claim is held, so the
        // reserved (empty) destination never outlives its reservation without
        // the rollback below.
        let (slug, worktree_path, branch, reservation) =
            timed_start_phase(&mut phase_timings_ms, "start_reservation", || {
                self.reserve_session_checkout(task, short_name, &placement.root, &start_base.commit)
            })?;
        let reserve_held = reserve_hold_started.elapsed();
        drop(lifecycle_claim);
        phase_timings_ms.insert(
            "lifecycle_lock_held_reserve".into(),
            u64::try_from(reserve_held.as_millis()).unwrap_or(u64::MAX),
        );

        // Outside the wide claim. Two adds in one repository are safe
        // concurrently: Git names each `worktrees/<id>` admin directory with
        // an atomic mkdir (suffixing on collision) and marks it `locked`
        // ("initializing") until the checkout is complete, so `git worktree
        // prune` keeps it; `-b` creates a distinct loose ref under its own
        // `<ref>.lock` and only reads packed-refs; the index, `index.lock` and
        // HEAD belong to the new worktree's own admin directory. The slug
        // reservation guarantees no other start uses this path or branch.
        crate::start_reservation::run_before_add_hook(&worktree_path, &branch);
        let add_started = std::time::Instant::now();
        // An agent waits on this checkout: unattended bulk deleters on its
        // volume yield the disk (the same marker a preparation step leaves)
        // until the add is done.
        // The directory comes from this broker's own storage context: a
        // library broker with fixture-owned host state must never write
        // into the host state the process environment names.
        let _foreground_io = self
            .storage_context
            .host_state_dir
            .as_deref()
            .map(crate::foreground_io::ForegroundIoMark::directory_under)
            .zip(worktree_path.parent())
            .and_then(|(directory, parent)| {
                crate::foreground_io::ForegroundIoMark::enter_in(&directory, "start", parent)
            });
        let added = timed_start_phase(&mut phase_timings_ms, "git_worktree_add", || {
            if vcs_backend == crate::vcs::VcsBackend::JjColocated {
                vcs_backend
                    .add_workspace(
                        &self.main_root,
                        crate::vcs::workspace_name_for(&slug),
                        &worktree_path,
                        &start_base.commit,
                    )
                    .map_err(|stderr| crate::GitError::Git {
                        args: "jj workspace add".into(),
                        stderr,
                    })?;
                let repo = GitRepo::discover(&worktree_path)?;
                {
                    let _span = crate::phase_telemetry::span("jj_workspace_branch_setup");
                    repo.create_branch_at(&branch, &start_base.commit)?;
                }
                Ok((repo, None))
            } else {
                self.repo.worktree_add_with_sparse_paths(
                    &worktree_path,
                    &branch,
                    &start_base.commit,
                    &sparse_paths,
                )
            }
        });
        let add_elapsed = add_started.elapsed();
        drop(_foreground_io);
        let split = |rollback: Option<&str>| {
            serde_json::json!({
                "reserve_held_ms": u64::try_from(reserve_held.as_millis()).unwrap_or(u64::MAX),
                "add_outside_lock_ms": u64::try_from(add_elapsed.as_millis()).unwrap_or(u64::MAX),
                "reservations_reaped": reap.reaped,
                "reaped_directories_removed": reap.removed_directories,
                "reaped_branches_removed": reap.removed_branches,
                "reaped_retained": reap.retained.len(),
                "rollback": rollback,
            })
        };
        let (worktree, sparse_setup_fallback) = match added {
            Ok(created) => created,
            Err(error) => {
                let primary = BrokerOpError::Git(error);
                let mut event = crate::audit::NewBrokerEvent::new(
                    crate::audit::BrokerStage::WorkspaceCreate,
                    crate::audit::BrokerOutcome::Error,
                    i64::try_from(add_elapsed.as_millis()).unwrap_or(i64::MAX),
                );
                event.base_target_sha = Some(start_base.commit.clone());
                event.metadata = serde_json::json!({
                    "workspace_slug": slug,
                    "vcs_backend": if vcs_backend == crate::vcs::VcsBackend::JjColocated { "jj_colocated" } else { "git_only" },
                    "error": primary.to_string(),
                });
                crate::warn_unrecorded(
                    "record failed workspace creation telemetry",
                    self.store.record_broker_event(&self.main_root, event),
                );
                let recovery = timed_start_phase(&mut phase_timings_ms, "start_rollback", || {
                    self.rollback_reserved_session_checkout(
                        &worktree_path,
                        &branch,
                        &start_base.commit,
                        reservation,
                    )
                });
                crate::phase_telemetry::attach(
                    "start_lifecycle_split",
                    split(Some(if recovery.is_empty() {
                        "clean"
                    } else {
                        "retained"
                    })),
                );
                if recovery.is_empty() {
                    return Err(primary);
                }
                return Err(BrokerOpError::StartAgentRollback {
                    primary: Box::new(primary),
                    recovery,
                });
            }
        };
        crate::phase_telemetry::attach("start_lifecycle_split", split(None));
        if let Some(reason) = sparse_plan_fallback {
            eprintln!(
                "warning: sparse checkout inputs were unavailable ({reason}); created a full checkout"
            );
        }
        if let Some(reason) = sparse_setup_fallback {
            eprintln!("warning: sparse checkout setup failed ({reason}); created a full checkout");
        }
        if placement.source == WorktreeRootSource::RepositoryConfig {
            // A failed lock must not fail the start, but it leaves the
            // registration unprotected while the drive is unplugged, so say so.
            crate::warn_unrecorded(
                "lock the worktree on the configured root against pruning",
                self.repo.worktree_lock(&worktree_path),
            );
        }
        Ok(CreatedSessionWorktree {
            phase_timings_ms,
            slug,
            branch,
            start_base,
            worktree,
            worktree_placement: placement,
            selected_promote_branch: selected_promote.branch,
            reservation,
        })
    }
}

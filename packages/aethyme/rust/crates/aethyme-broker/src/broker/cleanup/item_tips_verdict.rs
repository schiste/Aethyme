//! Judging one session against known delivery tips.

use super::*;

impl Broker {
    /// [`Self::cleanup_item_scanned`] with every local branch tip already read
    /// (see [`GitRepo::local_branch_tips`]). A plan visits every session ever
    /// recorded, most of whose branch and worktree are long gone; looking the
    /// branch up in one listing lets those return without forking `git`.
    pub(super) fn cleanup_item_scanned_with_tips(
        &self,
        session: &Session,
        scan: crate::SizeScan,
        records: &mut crate::measurement::SizeRecords,
        inspection: CleanupInspectionContext<'_>,
    ) -> Result<Option<CleanupWorktreePlan>, BrokerOpError> {
        let CleanupInspectionContext {
            branch_tips,
            live_checkouts,
            delivery_targets,
            landing_cache,
            status_limits,
            size_deadline,
            allow_adopted_path,
        } = inspection;
        let worktree_path = PathBuf::from(&session.worktree_path);
        // A retired checkout's tombstone is no checkout: never an orphaned
        // or unusable worktree to report or remove. The retirement lane owns
        // it (and expires it); here the path reads as already gone.
        let worktree_present =
            worktree_path.exists() && !tombstone_at_checkout_path(&worktree_path);
        let branch_ref = format!("refs/heads/{}", session.branch);
        let branch_tip = match branch_tips {
            Some(tips) => tips.get(&branch_ref).cloned(),
            None => self.repo.resolve_ref(&branch_ref),
        };
        if !worktree_present && branch_tip.is_none() {
            return Ok(None);
        }
        let unreachable = (!worktree_present)
            .then(|| {
                crate::worktree_location::unavailable_configured_location(
                    &self.main_root,
                    &worktree_path,
                )
            })
            .flatten();
        let broker_owned =
            unreachable.is_none() && self.is_broker_owned_worktree(session, &worktree_path);
        // A partially removed checkout may have lost its Git pointer. Its
        // durable finish intent can prove ownership without Git, but only
        // after validating the marked root and every recorded identity.
        let orphan_proof = if unreachable.is_none() && worktree_present {
            self.interrupted_finish_orphan_cleanup_proof(session)
        } else {
            None
        };
        let broker_owned = broker_owned || orphan_proof.is_some();
        let adopted_archive_path = if !broker_owned
            && allow_adopted_path
            && session.origin == SessionOrigin::Adopted
            && unreachable.is_none()
        {
            self.registered_adopted_worktree_matches(
                session,
                &worktree_path,
                status_limits.deadline,
            )?
        } else {
            false
        };
        let live_owner = if worktree_present {
            overlapping_live_checkout(session.id, &worktree_path, live_checkouts)
        } else {
            Ok(None)
        };
        let (estimated_bytes, estimated_inodes) = worktree_size_estimate(
            &worktree_path,
            &session.worktree_path,
            worktree_present,
            broker_owned && matches!(&live_owner, Ok(None)),
            scan,
            records,
            |path| match size_deadline {
                Some(deadline) => crate::disk_headroom::directory_usage_bounded(path, deadline),
                None => crate::disk_headroom::directory_usage_without_following_links(path).ok(),
            },
        );
        let (mut disposition, mut reason, provenance) = if let Err(reason) = &live_owner {
            (CleanupDisposition::InspectionFailed, reason.clone(), None)
        } else if let Ok(Some(live_id)) = live_owner {
            (
                CleanupDisposition::UnsafePath,
                format!(
                    "checkout overlaps live session {live_id}; preserved its worktree and branch"
                ),
                None,
            )
        } else if let Some(reason) = unreachable {
            // An unplugged drive is not a deleted worktree. Proposing cleanup
            // here would act on a checkout nobody can see, so it stays blocked
            // until the volume is back.
            (CleanupDisposition::InspectionFailed, reason, None)
        } else if !broker_owned && !adopted_archive_path {
            (
                CleanupDisposition::UnsafePath,
                "session path is outside the broker-owned worktree directory and is not an exact registered adopted checkout".into(),
                None,
            )
        } else if worktree_present {
            if let Some(proof) = orphan_proof {
                self.branch_provenance_disposition(
                    session,
                    &proof.head,
                    delivery_targets,
                    landing_cache,
                )?
            } else {
                match self.is_orphaned_worktree_of_this_repository_checked(&worktree_path) {
                    Err(error) => (
                        CleanupDisposition::InspectionFailed,
                        self.cleanup_inspection_failure(&error),
                        None,
                    ),
                    Ok(true) => (
                        CleanupDisposition::UnprovenProvenance,
                        "the orphaned checkout has no matching unfinished finish-cleanup proof; preserved it for inspection or an explicit force cleanup".into(),
                        None,
                    ),
                    Ok(false) if is_orphaned_worktree_directory(&worktree_path) => (
                        CleanupDisposition::InspectionFailed,
                        "the checkout is not a usable worktree and its repository ownership could not be proven; preserved it for inspection".into(),
                        None,
                    ),
                    Ok(false) => {
                        let eligibility = match delivery_targets {
                            CleanupDeliveryTargets::ArchivePreservation {
                                targets,
                                ancestry_memo,
                            } => self.cleanup_eligibility_with_provenance(
                                &worktree_path,
                                status_limits,
                                |head| {
                                    self.archive_preservation_ancestry(
                                        head,
                                        targets,
                                        ancestry_memo,
                                        status_limits.deadline,
                                    )
                                },
                            ),
                            CleanupDeliveryTargets::Snapshot(targets) => self
                                .cleanup_eligibility_with_status_limits(
                                    session.id,
                                    &worktree_path,
                                    targets,
                                    landing_cache,
                                    status_limits,
                                ),
                            CleanupDeliveryTargets::Fresh => {
                                let targets = self.cleanup_delivery_targets()?;
                                self.cleanup_eligibility_with_status_limits(
                                    session.id,
                                    &worktree_path,
                                    &targets,
                                    landing_cache,
                                    status_limits,
                                )
                            }
                            CleanupDeliveryTargets::SnapshotUnavailable => Ok((
                                CleanupDisposition::InspectionFailed,
                                CLEANUP_TARGET_SNAPSHOT_UNAVAILABLE.into(),
                                None,
                            )),
                        };
                        match eligibility {
                            Ok(result) => result,
                            Err(error) => (
                                CleanupDisposition::InspectionFailed,
                                self.cleanup_inspection_failure(&error),
                                None,
                            ),
                        }
                    }
                }
            }
        } else if let Some(session_head) = branch_tip.as_deref() {
            // Once the worktree is gone, only the branch remains to judge its
            // commit provenance. Existing orphan directories take the
            // proof-bound branch above because their remaining bytes are not
            // described by the commit alone.
            self.branch_provenance_disposition(
                session,
                session_head,
                delivery_targets,
                landing_cache,
            )?
        } else {
            unreachable!("entries without a worktree or a branch return None above")
        };
        if worktree_present
            && let Some(worktree_head) = provenance
                .as_ref()
                .map(|provenance| provenance.session_head.as_str())
            && branch_tip.as_deref() != Some(worktree_head)
        {
            // A detached worktree sitting somewhere other than its branch is
            // two commits to account for, not one, and the provenance above
            // only spoke for the branch. Removing the directory would drop
            // whatever the worktree is detached on.
            //
            // Unless both are durable. Then nothing is dropped, and refusing
            // only keeps a directory whose entire content exists on a remote.
            // Both must prove it: proving one and guessing the other is how a
            // detached head gets discarded quietly.
            let worktree_durable = self.remote_durability_evidence(worktree_head);
            let branch_durable = match branch_tip.as_deref() {
                // No branch left to lose, so the worktree head answers alone.
                None => Some(("(no branch ref)".to_string(), String::new())),
                Some(tip) => self.remote_durability_evidence(tip),
            };
            match (worktree_durable, branch_durable) {
                (Some((worktree_ref, _)), Some(_)) => {
                    disposition = CleanupDisposition::Eligible;
                    reason = format!(
                        "worktree is detached on {}, which diverges from the session branch; both are reachable from remote refs and verified current, so neither is lost ({worktree_ref})",
                        short_commit(worktree_head)
                    );
                }
                _ => {
                    disposition = CleanupDisposition::UnprovenProvenance;
                    reason = "session branch ref is missing or does not match the retained                               worktree HEAD"
                        .into();
                }
            }
        }
        let session_head = provenance
            .as_ref()
            .map(|provenance| provenance.session_head.as_str())
            .or(branch_tip.as_deref());
        let mut inspection_commands = Vec::new();
        if let Some(session_head) = session_head {
            inspection_commands.push(format!("git show --stat --oneline {session_head}"));
        }
        if let Some(provenance) = provenance.as_ref()
            && let Some(accepted_head) = provenance.accepted_session_head.as_deref()
            && accepted_head != provenance.session_head
        {
            inspection_commands.push(format!(
                "git log --oneline {accepted_head}..{}",
                provenance.session_head
            ));
        }
        Ok(Some(CleanupWorktreePlan {
            session_id: session.id,
            worktree_path: session.worktree_path.clone(),
            worktree_present,
            branch_ref,
            branch_tip: branch_tip.clone(),
            delete_branch: branch_tip.is_some(),
            origin: session.origin,
            disposition,
            provenance,
            estimated_bytes,
            estimated_inodes,
            reason,
            inspection_commands,
            force_cleanup_command: format!("aethyme broker finish cleanup {} --force", session.id),
        }))
    }
}

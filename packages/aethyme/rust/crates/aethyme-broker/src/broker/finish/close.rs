//! Closing one session.

use super::*;

impl Broker {
    pub(in super::super) fn finish_with_options_inner_with_retention_audit(
        &mut self,
        session_id: i64,
        options: FinishOptions,
        abandon_reason: Option<&str>,
        retention_audit: impl FnOnce(&Self, i64) -> Result<CleanupRetention, BrokerOpError>,
    ) -> Result<FinishReport, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let worktree_path = PathBuf::from(&session.worktree_path);
        let at_ms = now_ms();
        let latest_for_session = self.store.latest_merge_queue_for_session(session_id)?;
        let retention_warning =
            finish_retention_warning(crate::git::active_git_deadline().is_some(), || {
                retention_audit(self, at_ms)
            })?;
        // Cleanup is safe only when the repository policy can be read and
        // explicitly permits automation. A malformed policy therefore keeps
        // a worktree available for manual review rather than deleting it.
        let auto_cleanup_policy = crate::load_retention_policy(&self.main_root);
        let auto_cleanup_enabled = auto_cleanup_policy
            .as_ref()
            .is_ok_and(|policy| policy.auto_cleanup_worktrees_on_finish);
        let checkout_cleanup_request = if options.keep_worktree {
            None
        } else {
            self.checkout_cleanup_request_policy(&session)
        };
        let mut report = FinishReport {
            session_id,
            worktree_path: session.worktree_path.clone(),
            status: FinishStatus::Blocked,
            closed: false,
            dirty_paths: Vec::new(),
            unsubmitted_commits: 0,
            latest_queue_entry_id: latest_for_session.as_ref().map(|entry| entry.id),
            latest_queue_status: latest_for_session.as_ref().map(|entry| entry.status),
            delivery: self.finish_delivery(latest_for_session.as_ref()),
            representation: None,
            pending_work: FinishPendingWork::default(),
            leases_held: self.finish_leases(session_id, at_ms)?,
            last_gate: self.finish_last_gate(session_id)?,
            last_graph_integrity: self.finish_last_graph_integrity(session_id)?,
            unpushed_commits: None,
            cleanup_safe: false,
            cleanup: FinishCleanupReport::default(),
            recommended_next_action: None,
            summary: format!("session {session_id} is not finished yet"),
            warnings: retention_warning.into_iter().collect(),
            next_commands: Vec::new(),
        };

        if session.status == SessionStatus::Cleaned {
            report.closed = true;
            // A historical ledger state cannot prove current path absence:
            // the checkout may have been recreated or replaced by a symlink.
            match std::fs::symlink_metadata(&worktree_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    report.status = FinishStatus::AlreadyCleaned;
                    report.cleanup.completed = true;
                    report.cleanup.worktree_removed = true;
                    report.summary = format!("session {session_id} is already physically cleaned");
                }
                observation => {
                    report.status = FinishStatus::AlreadyClosed;
                    report.cleanup.kept = true;
                    report.summary = format!(
                        "session {session_id} is recorded cleaned, but physical cleanup is not confirmed"
                    );
                    report.warnings.push(match observation {
                        Ok(_) => "the recorded worktree path exists; retain it until current ownership and cleanup eligibility are revalidated".into(),
                        Err(error) => format!("cannot inspect the recorded worktree path: {error}; retain it pending verification"),
                    });
                    report
                        .next_commands
                        .push(format!("aethyme broker finish cleanup {session_id}"));
                }
            }
            self.finalize_finish_report(&mut report);
            return Ok(report);
        }
        if session.status == SessionStatus::Closed {
            report.status = FinishStatus::AlreadyClosed;
            report.closed = true;
            let policy_hold = session.origin == SessionOrigin::Spawned && !auto_cleanup_enabled;
            if options.keep_worktree || session.origin != SessionOrigin::Spawned || policy_hold {
                report.cleanup.kept = options.keep_worktree;
                report.summary = format!("session {session_id} is already closed");
                if policy_hold && !options.keep_worktree {
                    retain_by_policy(&mut report, auto_cleanup_policy.is_err());
                }
                // Only eligibility is read here, and it never depends on the
                // size, so this does not walk the checkout.
                report.cleanup_safe = self
                    .cleanup_item_scanned(
                        &session,
                        crate::SizeScan::Recorded,
                        &mut crate::measurement::SizeRecords::default(),
                    )?
                    .is_some_and(|item| item.eligible());
                if report.cleanup_safe {
                    report
                        .next_commands
                        .push(format!("aethyme broker finish cleanup {session_id}"));
                }
                self.finalize_finish_report(&mut report);
                return Ok(report);
            }
            self.run_finish_cleanup(&mut report, &session)?;
            return Ok(report);
        }

        let mut dirty_park_discard = None;
        if !worktree_path.exists() && self.parked_holds_unsaved_work(&session) {
            // The checkout was parked with unsaved work: it lives in the
            // snapshot alone, so a missing checkout is not "nothing to lose".
            match abandon_reason {
                None => {
                    let snapshot = super::super::snapshot::snapshot_ref(session_id);
                    report.warnings.push(format!(
                        "worktree has uncommitted changes: they are parked in {snapshot} (the \
                         checkout was removed); restore them, then commit them before finish, or \
                         discard them with --abandon --reason"
                    ));
                    report
                        .next_commands
                        .push(self.parked_restore_command(session_id));
                    report.next_commands.push(format!(
                        "aethyme broker finish --session {session_id} --abandon --reason \"<why>\""
                    ));
                    report.pending_work.worktree_missing = true;
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                Some(reason) => {
                    dirty_park_discard = self.guard_dirty_parked_close(&session, Some(reason))?;
                }
            }
        }
        if !worktree_path.exists() {
            report.pending_work.worktree_missing = true;
            report.status = FinishStatus::Closed;
            report.closed = true;
            if session.origin == SessionOrigin::Spawned && !options.keep_worktree {
                self.run_finish_cleanup(&mut report, &session)?;
                // Recorded only now that the close and cleanup succeeded.
                self.record_dirty_park_discard(&session, dirty_park_discard.take())?;
                return Ok(report);
            }
            report.cleanup.kept = options.keep_worktree;
            report.summary = format!(
                "session {session_id} closed in broker state; worktree was already missing"
            );
            report.warnings.push(
                "worktree path was already absent; no broker-owned physical cleanup was attempted"
                    .into(),
            );
            self.finalize_finish_report(&mut report);
            self.persist_finish_report(&report, None)?;
            self.record_dirty_park_discard(&session, dirty_park_discard.take())?;
            return Ok(report);
        }

        let checkout = GitRepo::discover(&worktree_path)?;
        let head = checkout.head_commit()?;
        report.dirty_paths = checkout.dirty_paths()?;

        let queue = self
            .store
            .latest_merge_queue_for_session_and_head(session_id, &head)?;
        let latest_for_session = queue.last();
        report.latest_queue_entry_id = latest_for_session.map(|entry| entry.id);
        report.latest_queue_status = latest_for_session.map(|entry| entry.status);
        report.delivery = self.finish_delivery(latest_for_session);
        let delivery = self.head_delivery(&session, &checkout, &head, &queue)?;
        if let Some(entry) = delivery.visible_entry {
            report.latest_queue_entry_id = Some(entry.id);
            report.latest_queue_status = Some(entry.status);
            report.delivery = self.finish_delivery(Some(entry));
        }
        report.representation = delivery.representation;
        if delivery.on_remote_default || delivery.default_landing.is_some() {
            report.delivery.published = true;
        }
        report.unsubmitted_commits = delivery.unsubmitted_commits;

        if !report.dirty_paths.is_empty() {
            // `dirty_paths` lists every untracked file because cleanup safety
            // depends on it; the warning counts the way `git status` does, so
            // one untracked build folder reads as one entry, not thousands.
            let uncommitted = checkout
                .uncommitted_summary()
                .ok()
                .filter(|summary| !summary.is_empty())
                .map_or_else(
                    || {
                        format!(
                            "{} uncommitted or untracked {}",
                            report.dirty_paths.len(),
                            plural_word(report.dirty_paths.len(), "path", "paths")
                        )
                    },
                    |summary| format!("uncommitted changes: {}", summary.describe(5)),
                );
            report.warnings.push(format!(
                "worktree has {uncommitted}; commit through the managed pre-commit lane before finish"
            ));
            report
                .next_commands
                .push(format!("git -C {} status --short", session.worktree_path));
            report
                .next_commands
                .push(format!("git -C {} add ...", session.worktree_path));
            report
                .next_commands
                .push(format!("git -C {} commit", session.worktree_path));
            if crate::session_push::session_push_enabled(&self.repo) {
                report
                    .next_commands
                    .push(format!("aethyme broker push --session {session_id}"));
            }
            self.finalize_finish_report(&mut report);
            return Ok(report);
        }

        if let Some(entry) = delivery
            .latest_for_head
            .filter(|_| !delivery.head_is_delivered)
        {
            match entry.status {
                // Nothing promotes, so every verified entry stays `Verified`;
                // demanding a promotion before finish would block every
                // session permanently (#290 phase 2.2).
                MergeStatus::Promoted | MergeStatus::ExternallyLanded | MergeStatus::Verified => {}
                MergeStatus::Conflict => {
                    report.warnings.push(format!(
                        "latest submit qid {} conflicted; repair and resubmit before finish",
                        entry.id
                    ));
                    report.next_commands.push(format!(
                        "aethyme broker advanced repair --session {session_id}"
                    ));
                    report
                        .next_commands
                        .push(format!("aethyme broker submit --session {session_id}"));
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                MergeStatus::Rejected => {
                    let environmental = crate::exit_status::failures_are_environmental(
                        gate_failures(entry.details_json.as_deref())
                            .iter()
                            .map(|failure| failure.failure_class.as_deref()),
                    );
                    report.warnings.push(if environmental {
                        format!(
                            "latest submit qid {} reported an environment or resource error; inspect \
                             the gate log before deciding whether to fix code or retry",
                            entry.id
                        )
                    } else {
                        format!(
                            "latest submit qid {} was rejected; commit a fix and resubmit before finish",
                            entry.id
                        )
                    });
                    report
                        .next_commands
                        .push(format!("aethyme broker submit --session {session_id}"));
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                // A deferred entry is `Submitted` too, but nothing is running
                // it: "wait for it" would leave the agent waiting forever.
                MergeStatus::Submitted if submission_was_deferred(entry) => {
                    report.warnings.push(format!(
                        "latest submit qid {} was deferred: a gate did not complete on this host, \
                         so the change was not judged; inspect gate evidence and use only \
                         authorized validation before retrying. Remote checks do not complete \
                         the broker submission",
                        entry.id
                    ));
                    report
                        .next_commands
                        .push(format!("aethyme broker submit --session {session_id}"));
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                MergeStatus::Submitted | MergeStatus::Simulating => {
                    report.warnings.push(format!(
                        "queue entry {} is still {}; wait for it before finish",
                        entry.id,
                        entry.status.as_str()
                    ));
                    report
                        .next_commands
                        .push("aethyme broker advanced queue".into());
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                MergeStatus::Superseded => {}
            }
        }

        // `--abandon --reason` closes over undelivered work too, as its help
        // promises: otherwise a session whose work never lands can only be
        // closed by a lower-level command.
        // Recorded only once every refusal check below has passed, so a
        // refused retry never records an abandonment that did not happen.
        let abandon_undelivered = abandon_reason
            .filter(|_| report.unsubmitted_commits > 0)
            .map(|reason| (report.unsubmitted_commits, reason));
        if abandon_undelivered.is_none() && report.unsubmitted_commits > 0 {
            // The guard is right either way -- these commits exist nowhere but
            // this branch, and closing a session holding the only copy is what
            // #222 exists to prevent. What differs is the remedy.
            //
            // `submit` has already run and can never satisfy this: it verifies
            // and moves nothing by design (#290 phase 2.2). Naming it anyway sends the operator
            // round a loop with no exit, which is the shape of the engine-pin
            // refusal in #254. The reachable path is to land the work by pull
            // request: finish recognises it once the fetched default branch
            // holds it.
            let has_default = self.repo.upstream_default().is_some();
            // With no fetched default branch there is nothing to push to,
            // so name the landing that this repository can actually do.
            let land = if has_default {
                "push the session branch and merge its pull request; finish recognises the \
                 work once the fetched default branch holds it"
            } else {
                "merge the session branch into the local default branch, then prove it landed"
            };
            report.warnings.push(format!(
                "HEAD has {} committed {} not represented on any delivery target. This \
                 repository does not promote, so submitting again cannot change that — {land}; \
                 or close without it with --abandon --reason",
                report.unsubmitted_commits,
                plural_word(report.unsubmitted_commits as usize, "change", "changes")
            ));
            // Every command named here can change the state it reports. Where
            // the work lands by pull request, `push --pr` publishes it (and
            // fetches the default branch, so a merged one is then seen);
            // elsewhere `scan` is read-only and its output names `record` with
            // the real digest, which a placeholder could not.
            if has_default && crate::session_push::session_push_enabled(&self.repo) {
                report
                    .next_commands
                    .push(format!("aethyme broker push --session {session_id} --pr"));
            } else {
                report.next_commands.push(format!(
                    "aethyme broker advanced representation scan --session {session_id}"
                ));
            }
            report.next_commands.push(format!(
                "aethyme broker finish --session {session_id} --abandon --reason \"<why>\""
            ));
            self.finalize_finish_report(&mut report);
            return Ok(report);
        }

        // A gate running for this session still relies on what it leased:
        // closing now would release those leases under it (#358). Unknown
        // pidfiles count as running, so this fails closed.
        let running_gates = crate::gates::running_session_gates(&self.main_root, session_id);
        if !running_gates.is_empty() {
            report.warnings.push(format!(
                "gate {} is still running for this session; its leases stay held until it ends",
                running_gates.join(", ")
            ));
            report.next_commands.push(format!(
                "wait for the gate to end, then: aethyme broker finish --session {session_id}"
            ));
            self.finalize_finish_report(&mut report);
            return Ok(report);
        }

        // Under the push lane a session is not done while its commits exist
        // only here: closing it is what turned 94 worktrees into the sole
        // copies of their work (see `unpushed`). Abandoning stays possible,
        // but only on the record.
        // Work the fetched default branch already holds is on the remote,
        // even once a squash merge deleted the branch that carried it.
        if delivery.default_landing.is_none()
            && let Some((unpushed_head, unpushed)) = self.unpushed_close_check(&session)
        {
            report.unpushed_commits = Some(unpushed);
            match abandon_reason {
                None => {
                    report.warnings.push(format!(
                        "HEAD has {unpushed} {} on no remote; push the session branch before \
                         finish, or abandon them explicitly with a reason",
                        plural_word(unpushed as usize, "commit", "commits")
                    ));
                    report
                        .next_commands
                        .push(format!("aethyme broker push --session {session_id}"));
                    report.next_commands.push(format!(
                        "aethyme broker finish --session {session_id} --abandon --reason \"<why>\""
                    ));
                    self.finalize_finish_report(&mut report);
                    return Ok(report);
                }
                Some(_) if abandon_undelivered.is_some() => {}
                Some(reason) => {
                    self.record_abandoned_unpushed(&session, &unpushed_head, unpushed, reason)?;
                    report.warnings.push(format!(
                        "closed with {unpushed} unpushed {} abandoned: {reason}",
                        plural_word(unpushed as usize, "commit", "commits")
                    ));
                }
            }
        } else if crate::session_push::session_push_enabled(&self.repo) {
            report.unpushed_commits = Some(0);
        }

        if let Some((count, reason)) = abandon_undelivered {
            self.record_abandoned_unpushed(
                &session,
                &head,
                u32::try_from(count).unwrap_or(u32::MAX),
                reason,
            )?;
            report.warnings.push(format!(
                "closed with {count} undelivered committed {} abandoned: {reason}",
                plural_word(count as usize, "change", "changes")
            ));
        }

        // The landing is established, so this session's verified rows are
        // terminal: retention prunes them instead of keeping them forever.
        if let Some(landing) = delivery.default_landing.as_ref() {
            match self.mark_landed_queue_entries(session_id, &head, landing) {
                Ok(marked)
                    if report
                        .latest_queue_entry_id
                        .is_some_and(|id| marked.contains(&id)) =>
                {
                    report.latest_queue_status = Some(MergeStatus::ExternallyLanded);
                }
                Ok(_) => {}
                Err(error) => report.warnings.push(format!(
                    "could not mark the landed queue entries terminal; retention keeps them: {error}"
                )),
            }
        }

        report.status = FinishStatus::Closed;
        report.closed = true;
        report.summary = format!("session {session_id} closed; worktree retained");
        report.cleanup_safe =
            self.finish_cleanup_safe(session_id, &worktree_path, &report.dirty_paths)?;
        let broker_owned = session.origin == SessionOrigin::Spawned
            && self.is_broker_owned_worktree(&session, &worktree_path);
        if options.keep_worktree {
            report.cleanup.kept = true;
        }
        if report.cleanup_safe && broker_owned && !options.keep_worktree && auto_cleanup_enabled {
            self.run_finish_cleanup(&mut report, &session)?;
            return Ok(report);
        }
        // Why the checkout stays in the pool, on the session, for the
        // retirement lane (`finish_retire_kept_<reason>`).
        self.record_finish_keep(
            session_id,
            if options.keep_worktree {
                "keep_worktree"
            } else if !report.cleanup_safe && !report.dirty_paths.is_empty() {
                "dirty"
            } else if !report.cleanup_safe {
                "not_proven_safe"
            } else if !broker_owned {
                "not_broker_owned"
            } else {
                "policy_disabled"
            },
        );
        if report.cleanup_safe {
            if broker_owned && !options.keep_worktree && !auto_cleanup_enabled {
                retain_by_policy(&mut report, auto_cleanup_policy.is_err());
            }
            report
                .next_commands
                .push(format!("aethyme broker finish cleanup {session_id}"));
        } else if worktree_path.as_path() != self.main_root.as_path() {
            report.warnings.push(
                "cleanup not suggested yet; cleanup only removes worktrees with no dirty paths \
                 and no commits beyond main"
                    .into(),
            );
        }
        self.finalize_finish_report(&mut report);
        self.persist_finish_report(&report, checkout_cleanup_request)?;
        if checkout_cleanup_request.is_some() {
            self.wake_checkout_cleanup_after_close(session_id, &mut report.cleanup);
        }
        Ok(report)
    }
}

fn retain_by_policy(report: &mut FinishReport, unreadable: bool) {
    let session_id = report.session_id;
    report.cleanup.kept = true;
    if unreadable {
        report.summary = format!(
            "session {session_id} closed; worktree retained because retention policy could not be loaded"
        );
        report.warnings.push(
            "automatic finish cleanup was skipped because the repository retention policy could not be loaded"
                .into(),
        );
    } else {
        report.summary =
            format!("session {session_id} closed; worktree retained by repository policy");
        report
            .warnings
            .push("automatic finish cleanup is disabled by repository policy".into());
    }
}

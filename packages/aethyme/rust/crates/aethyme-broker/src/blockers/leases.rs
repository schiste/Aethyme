//! Blockers from leases.

use super::*;

impl Broker {
    pub(super) fn resource_lease_blockers(&self) -> Result<Vec<Blocker>, BrokerOpError> {
        let resource_db_path = self.captured_host_resource_db_path()?;
        let coordinator = crate::HostResourceCoordinator::open_read_only(resource_db_path)
            .map_err(|error| BrokerOpError::InvalidCoordinatedOperation {
                reason: error.to_string(),
            })?;
        let leases = coordinator.quarantined_leases().map_err(|error| {
            BrokerOpError::InvalidCoordinatedOperation {
                reason: error.to_string(),
            }
        })?;
        if leases.is_empty() {
            return Ok(Vec::new());
        }

        let repository = self.origin_fingerprint();
        // Recorded path digests answer almost every lease. The canonical
        // form of each checkout costs a `stat` chain per live session, so it
        // is added only once a lease of this repository names no recorded
        // path.
        let mut sessions = {
            let _span = crate::phase_telemetry::span("blockers_resource_lease_owners");
            self.sessions_by_worktree_fingerprint(false)?
        };
        let mut canonical_added = false;
        let mut found = Vec::new();
        for lease in leases {
            if !canonical_added
                && lease.repository == repository
                && !sessions
                    .iter()
                    .any(|(fp, _, _)| *fp == lease.worktree_fingerprint)
            {
                let _span = crate::phase_telemetry::span("blockers_resource_lease_owners");
                sessions = self.sessions_by_worktree_fingerprint(true)?;
                canonical_added = true;
            }
            if lease.repository != repository
                && !sessions
                    .iter()
                    .any(|(fp, _, _)| *fp == lease.worktree_fingerprint)
            {
                continue;
            }
            let owner = sessions
                .iter()
                .find(|(fp, _, _)| *fp == lease.worktree_fingerprint)
                .map(|(_, id, status)| (*id, *status));
            let holder_alive = lease
                .holder_pid
                .is_some_and(|pid| process_alive(i64::from(pid)));
            let owner_closed = owner.is_some_and(|(_, status)| status.is_closed());
            let safe = !holder_alive && owner_closed;
            let allocations = lease
                .allocations
                .iter()
                .map(|allocation| format!("{}={}", allocation.key, allocation.value))
                .collect::<Vec<_>>()
                .join(", ");
            found.push(Blocker {
                id: format!("resource:{}", lease.lease_id),
                kind: BlockerKind::ResourceLease,
                scope: BlockerScope::Host,
                cause: format!(
                    "resource lease generation {} ({allocations}) is quarantined{}{}; it holds \
                     that capacity until it is reconciled",
                    lease.generation,
                    match lease.holder_pid {
                        Some(pid) if holder_alive => format!(", holder pid {pid} is still running"),
                        Some(pid) => format!(", holder pid {pid} is gone"),
                        None => String::new(),
                    },
                    match owner {
                        Some((id, status)) =>
                            format!(", owned by session {} ({})", id, status.as_str()),
                        None => String::new(),
                    },
                ),
                session_id: owner.map(|(id, _)| id),
                clear: if safe {
                    format!(
                        "{UNBLOCK} {}",
                        shell_quote(&format!("resource:{}", lease.lease_id))
                    )
                } else {
                    format!(
                        "{UNBLOCK} {} --confirm {}",
                        shell_quote(&format!("resource:{}", lease.lease_id)),
                        lease.generation
                    )
                },
                safe_to_clear_automatically: safe,
                inspect: None,
            });
        }
        Ok(found)
    }

    /// What clears a stale session's lease when its worktree still exists.
    /// `finish` releases the lease only when it can close the session, and it
    /// refuses while the session holds work that exists nowhere else (#222).
    /// Naming `finish` then sends the operator round a refusal (#637), so the
    /// same checks `finish` makes decide the command named here. Read-only;
    /// a check that cannot be read falls back to `finish`, whose own refusal
    /// names the remedy.
    pub(super) fn stale_lease_remedy(
        &self,
        session: &crate::types::Session,
        queue: Option<&[crate::MergeQueueEntry]>,
    ) -> StaleLeaseRemedy {
        let id = session.id;
        let finish = Self::finish_remedy(id);
        let Ok(checkout) = GitRepo::discover(Path::new(&session.worktree_path)) else {
            return finish;
        };
        if checkout.dirty_paths().is_ok_and(|dirty| !dirty.is_empty()) {
            return StaleLeaseRemedy {
                clear: format!(
                    "git -C {} status --short",
                    shell_quote(&session.worktree_path)
                ),
                pending: Some("its worktree has uncommitted changes".into()),
            };
        }
        let Ok(head) = checkout.head_commit() else {
            return finish;
        };
        let Some(queue) = queue else {
            return finish;
        };
        if let Ok(delivery) = self.head_delivery(session, &checkout, &head, queue)
            && delivery.unsubmitted_commits > 0
        {
            let count = delivery.unsubmitted_commits;
            let changes = if count == 1 { "change" } else { "changes" };
            return StaleLeaseRemedy {
                // Submitting again cannot represent the work; landing it by
                // pull request can, and without a remote, proving it landed
                // locally can.
                clear: if self.repo_handle().upstream_default().is_some()
                    && crate::session_push::session_push_enabled(self.repo_handle())
                {
                    format!("aethyme broker push --session {id} --pr")
                } else {
                    format!("aethyme broker advanced representation scan --session {id}")
                },
                pending: Some(format!(
                    "its HEAD has {count} committed {changes} not yet delivered"
                )),
            };
        }
        if let Some((_, unpushed)) = self.unpushed_close_check(session) {
            let commits = if unpushed == 1 { "commit" } else { "commits" };
            return StaleLeaseRemedy {
                clear: format!("aethyme broker push --session {id}"),
                pending: Some(format!("its HEAD has {unpushed} {commits} on no remote")),
            };
        }
        finish
    }

    /// The pre-#637 advice: `finish`, which refuses with its own remedy when
    /// work is pending. Used when the checks cannot be read or run in time.
    fn finish_remedy(session_id: i64) -> StaleLeaseRemedy {
        StaleLeaseRemedy {
            clear: format!("aethyme broker finish --session {session_id}"),
            pending: None,
        }
    }
}

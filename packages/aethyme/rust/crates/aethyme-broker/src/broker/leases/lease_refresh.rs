//! Refreshing implicit leases from what sessions changed.

use super::*;

impl Broker {
    /// Recompute the implicit leases of every session that is still
    /// working (active or idle) from its diff against its recorded base
    /// (ignore rules applied), then return the overlap set between those
    /// sessions. Overlaps are classified per session pair and announced once
    /// per pair: when it starts overlapping, and again only when its severity
    /// or conflicting paths change (see `overlap_pairs`).
    ///
    /// Stale sessions are left out: their recorded leases stay as data, but
    /// they are neither rescanned nor paired. Nobody is working there to
    /// coordinate with, and in a repository with dozens of abandoned sessions
    /// rescanning and pairing them made every `status` run Git hundreds of
    /// times. A stale session that resumes work becomes active again and is
    /// included from its next refresh.
    ///
    /// Sessions whose worktree is gone or whose base no longer resolves
    /// are skipped, never fatal: lease freshness must not take the broker
    /// down.
    pub fn refresh_leases(&mut self) -> Result<Vec<crate::leases::Overlap>, BrokerOpError> {
        self.refresh_leases_including(None)
    }

    /// [`Broker::refresh_leases`], always rescanning `acting` as well: the
    /// session whose own command (submit, claim, guarded exec) needs its
    /// leases current even when it has been quiet long enough to read as
    /// stale.
    pub(crate) fn refresh_leases_including(
        &mut self,
        acting: Option<i64>,
    ) -> Result<Vec<crate::leases::Overlap>, BrokerOpError> {
        self.refresh_leases_including_with_claim_preparation(acting, None, true)
    }

    fn refresh_leases_including_with_claim_preparation(
        &mut self,
        acting: Option<i64>,
        preparation: Option<&LeaseClaimPreparation>,
        classify_overlaps: bool,
    ) -> Result<Vec<crate::leases::Overlap>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("lease_refresh");
        use crate::leases::{LeaseIgnoreRules, detect_overlaps};

        let rules = LeaseIgnoreRules::load(&self.main_root);
        // The baseline refs are the same for every session; resolving them
        // inside the loop cost git subprocesses per live session.
        let refs = self.baseline_refs();
        if let Some(preparation) = preparation {
            preparation.check()?;
        }
        let mut coordinating = self.coordinating_session_ids()?;
        if let Some(preparation) = preparation {
            preparation.check()?;
        }
        coordinating.extend(acting);
        let mut pending_implicit_leases = Vec::new();
        let sessions = self.store.live_sessions()?;
        if let Some(preparation) = preparation {
            for session in sessions {
                preparation.check()?;
                if !coordinating.contains(&session.id) {
                    continue;
                }
                let Some(paths) =
                    implicit_lease_paths(&session, &rules, &refs, ChangedFilesScan::Acting)
                else {
                    // `baseline_refs`, baseline and
                    // changed-file helpers deliberately hide ordinary Git
                    // failures behind `Option`. A timeout is different: a
                    // lease claim must stop rather than treating that
                    // incomplete scan as an empty or absent worktree.
                    preparation.check()?;
                    continue;
                };
                preparation.check()?;
                pending_implicit_leases.push((session.id, paths));
            }
        } else {
            // Each scan stats one session's whole working tree, and the
            // sessions share nothing, so they are scanned side by side. One
            // after another, 32 sessions took 6.9 s of every status refresh
            // in a 300-session repository on 2026-11-11; four at a time
            // halved it. A lease claim keeps the serial loop above because
            // it must stop at its deadline between sessions.
            let sessions = sessions
                .into_iter()
                .filter(|session| coordinating.contains(&session.id))
                .collect::<Vec<_>>();
            let _span = crate::phase_telemetry::span("implicit_lease_scan_all");
            let scanned = crate::worktree_report::inspect_in_parallel(&sessions, |session| {
                // Only the acting session decides anything here; every
                // other session's changes feed overlap reports, which never
                // refuse, so their answers may be reused.
                implicit_lease_paths(
                    session,
                    &rules,
                    &refs,
                    if acting == Some(session.id) {
                        ChangedFilesScan::Acting
                    } else {
                        ChangedFilesScan::Peer
                    },
                )
            });
            pending_implicit_leases.extend(
                sessions
                    .iter()
                    .zip(scanned)
                    .filter_map(|(session, paths)| Some((session.id, paths?))),
            );
        }
        if preparation.is_none() {
            let _span = crate::phase_telemetry::span("implicit_lease_store");
            self.store
                .set_implicit_leases_batch(&pending_implicit_leases)?;
        } else if let Some(preparation) = preparation {
            preparation.check()?;
            for (session_id, paths) in pending_implicit_leases {
                preparation.check()?;
                self.store.set_implicit_leases(session_id, &paths)?;
            }
        }

        let after = {
            let _span = crate::phase_telemetry::span("lease_overlap_detection");
            detect_overlaps(&self.coordinating_leases(&coordinating)?)
        };
        if let Some(preparation) = preparation {
            preparation.check()?;
        }
        if classify_overlaps {
            self.classify_and_announce_overlaps(&after)?;
        } else {
            self.defer_overlap_classification(&after)?;
        }
        if let Some(preparation) = preparation {
            preparation.check()?;
        }
        self.store
            .meta_set("leases.refreshed_at_ms", &now_ms().to_string())?;
        if let Some(preparation) = preparation {
            preparation.check()?;
        }
        Ok(after)
    }

    /// Sessions someone may still be working in: live, with activity
    /// within the stale threshold. Read without persisting status
    /// transitions.
    pub(in super::super) fn coordinating_session_ids(
        &self,
    ) -> Result<std::collections::BTreeSet<i64>, BrokerOpError> {
        let now = now_ms();
        Ok(self
            .agents_snapshot(now)?
            .into_iter()
            // Stale by activity, not by PID: a spawned session whose command
            // has exited still holds work that needs its leases.
            .filter(|agent| {
                matches!(
                    agent.session.status,
                    SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
                ) && now.saturating_sub(agent.activity_at) <= STALE_AFTER_MS
            })
            .map(|agent| agent.session.id)
            .collect())
    }
}

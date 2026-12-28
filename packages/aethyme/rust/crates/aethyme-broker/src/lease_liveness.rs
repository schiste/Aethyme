//! Whether a lease's holder is still working (#360).
//!
//! A lease belongs to a session, and a session belongs to the agent process
//! that started or adopted it (#542, `session_holder`). So a lease is as live
//! as that process: running means `active` (or `idle` when it has issued no
//! broker command for a while), gone means `stale`. A stale lease keeps its
//! hold for a visible grace period, so a holder that crashed mid-edit can come
//! back, and only past that grace does it stop counting as a conflict. It is
//! still listed either way.
//!
//! When the broker cannot tell -- no recorded holder, no process table, an
//! unidentified caller -- the lease is `unknown`, and unknown is never read as
//! dead: it keeps whatever hold the session's own status gives it.

use std::path::Path;

mod abandonment;
mod assessment;
mod for_removal;
mod gone_since;
mod observe;
mod policy_loading;
mod record_gone;

pub(crate) use abandonment::assess_for_abandonment;
pub(crate) use abandonment::assess_for_abandonment_moved_on;
pub(crate) use abandonment::assess_for_abandonment_with_task_lease_expiry;
pub use assessment::assess;
pub use assessment::released_by_grace;
use for_removal::assess_for_cleanup;
use for_removal::assess_for_cleanup_with_task_lease_expiry;
pub(crate) use gone_since::gone_holder_recorded;
use gone_since::gone_since_anchored_to_boot;
use gone_since::recorded_gone_since;
pub use observe::observe_holder;
use observe::observe_holder_for_cleanup;
pub(crate) use record_gone::record_gone_holder_for_abandoned_session;
pub use record_gone::record_gone_holders;

/// Default for `[leases] idle_minutes`.
pub const DEFAULT_IDLE_MINUTES: i64 = 30;

/// Default for `[leases] stale_grace_minutes`.
pub const DEFAULT_STALE_GRACE_MINUTES: i64 = 15;

/// Liveness thresholds, from `.aethyme/config.toml` `[leases]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseLivenessPolicy {
    pub idle_ms: i64,
    pub stale_grace_ms: i64,
}

impl Default for LeaseLivenessPolicy {
    fn default() -> Self {
        Self {
            idle_ms: DEFAULT_IDLE_MINUTES * 60_000,
            stale_grace_ms: DEFAULT_STALE_GRACE_MINUTES * 60_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseLiveness {
    /// The holder process is running and used the broker recently.
    Active,
    /// The holder process is running but quiet past `idle_minutes`. The lease
    /// still counts as an overlap, like an active one. No lease refuses; an
    /// overlap is reported as a warning.
    Idle,
    /// The holder process is gone. Within the grace period the lease still
    /// holds; past it, it is no longer a conflict.
    Stale,
    Released,
    /// Liveness could not be established. Never treated as dead.
    Unknown,
}

impl LeaseLiveness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Idle => "idle",
            Self::Stale => "stale",
            Self::Released => "released",
            Self::Unknown => "unknown",
        }
    }
}

/// What the liveness verdict rests on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeaseLivenessEvidence {
    /// One of `holder_running`, `holder_gone`, `holder_moved_on`,
    /// `task_lease_expired`, `released`, `no_recorded_holder`,
    /// `process_table_unavailable`.
    pub basis: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder_pid: Option<i64>,
    /// Latest broker activity of the holding session, epoch ms.
    pub last_activity_at: i64,
    /// When the broker first saw the holder gone, epoch ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_since: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ends_at: Option<i64>,
    /// Whether the lease still counts as a conflict for another session.
    pub holds: bool,
}

/// One lease with its liveness, as `broker status --json` and
/// `leases explain` report it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeaseLivenessView {
    pub lease_id: i64,
    pub session_id: i64,
    pub path: String,
    pub kind: crate::LeaseKind,
    pub liveness: LeaseLiveness,
    pub liveness_evidence: LeaseLivenessEvidence,
}

/// What the broker observed about a lease's holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolderObservation {
    Running,
    /// The exact live holder's opted-in task lease has expired. This is a
    /// distinct basis from process death: the holder process remains alive,
    /// but the persisted task lease and its stale grace have elapsed.
    TaskLeaseExpired {
        since: i64,
    },
    /// The exact live holder was bound to a different session after this
    /// session's last activity, at `since` (epoch ms): it has moved on, so its
    /// explicit claims here stop holding once the stale grace has run from
    /// that binding. Distinct from process death: the holder process lives.
    MovedOn {
        since: i64,
    },
    /// Gone; `since` is when the broker first saw it gone (epoch ms).
    Gone {
        since: i64,
    },
    NoRecordedHolder,
    ProcessTableUnavailable,
}

/// Classify one lease. Pure, so every state is testable without processes.
pub fn classify(
    released: bool,
    holder: &HolderObservation,
    holder_pid: Option<i64>,
    last_activity_at: i64,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
) -> (LeaseLiveness, LeaseLivenessEvidence) {
    let evidence = |basis, stale_since, grace_ends_at, holds| LeaseLivenessEvidence {
        basis,
        holder_pid,
        last_activity_at,
        stale_since,
        grace_ends_at,
        holds,
    };
    if released {
        return (
            LeaseLiveness::Released,
            evidence("released", None, None, false),
        );
    }
    match holder {
        HolderObservation::Running => {
            let quiet = now_ms.saturating_sub(last_activity_at) > policy.idle_ms;
            let liveness = if quiet {
                LeaseLiveness::Idle
            } else {
                LeaseLiveness::Active
            };
            (liveness, evidence("holder_running", None, None, true))
        }
        HolderObservation::TaskLeaseExpired { since } => {
            let grace_ends_at = since.saturating_add(policy.stale_grace_ms);
            (
                LeaseLiveness::Stale,
                evidence(
                    "task_lease_expired",
                    Some(*since),
                    Some(grace_ends_at),
                    now_ms < grace_ends_at,
                ),
            )
        }
        HolderObservation::MovedOn { since } => {
            let grace_ends_at = since.saturating_add(policy.stale_grace_ms);
            (
                LeaseLiveness::Stale,
                evidence(
                    "holder_moved_on",
                    Some(*since),
                    Some(grace_ends_at),
                    now_ms < grace_ends_at,
                ),
            )
        }
        HolderObservation::Gone { since } => {
            let grace_ends_at = since.saturating_add(policy.stale_grace_ms);
            (
                LeaseLiveness::Stale,
                evidence(
                    "holder_gone",
                    Some(*since),
                    Some(grace_ends_at),
                    now_ms < grace_ends_at,
                ),
            )
        }
        HolderObservation::NoRecordedHolder => (
            LeaseLiveness::Unknown,
            evidence("no_recorded_holder", None, None, true),
        ),
        HolderObservation::ProcessTableUnavailable => (
            LeaseLiveness::Unknown,
            evidence("process_table_unavailable", None, None, true),
        ),
    }
}

/// `lstart` has one-second resolution, and a local time in the repeated hour
/// of a daylight-saving change reads up to an hour off.
const LSTART_AMBIGUITY_MS: i64 = 60 * 60 * 1_000 + 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoneHolderWrite {
    Skipped,
    Recorded,
    DatabaseBusy,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    fn policy() -> LeaseLivenessPolicy {
        LeaseLivenessPolicy {
            idle_ms: 30 * MINUTE,
            stale_grace_ms: 15 * MINUTE,
        }
    }

    fn shared_holder_fixture() -> (
        tempfile::TempDir,
        crate::BrokerStore,
        i64,
        crate::session_holder::AgentProcess,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::BrokerStore::open(&dir.path().join("broker.db")).unwrap();
        let session = store
            .register_session(&crate::NewSession {
                worktree_path: "/tmp/shared-holder-fixture".into(),
                branch: "agent/shared-holder-fixture".into(),
                origin: crate::SessionOrigin::Adopted,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let holder = crate::session_holder::AgentProcess {
            pid: 3731,
            started: "Fri Oct 23 08:42:41 2026".into(),
            command: "/opt/codex app-server --listen local".into(),
        };
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &holder,
                    "registered",
                    None,
                )),
            )
            .unwrap();
        (dir, store, session.id, holder)
    }

    fn bind_holder(
        store: &mut crate::BrokerStore,
        session_id: i64,
        holder: &crate::session_holder::AgentProcess,
    ) -> i64 {
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session_id),
                Some(&crate::events::session_holder_bound_payload(
                    holder,
                    "registered",
                    None,
                )),
            )
            .unwrap();
        store
            .latest_session_holder_event(session_id)
            .unwrap()
            .unwrap()
            .id
    }

    #[test]
    fn abandoned_lease_check_records_gone_once_and_rebind_starts_a_new_grace() {
        let (_dir, mut store, id, mut holder) = shared_holder_fixture();
        holder.pid = i64::MAX;
        holder.started = "Mon Oct 26 08:42:41 2026".into();
        let binding = bind_holder(&mut store, id, &holder);
        let absent = crate::session_holder::ProcessTable::default();

        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                binding,
                &holder,
                Some(&absent),
                None,
            )
            .unwrap(),
            GoneHolderWrite::Recorded
        );
        let first_gone = store.latest_session_holder_gone_event(id).unwrap().unwrap();
        assert!(first_gone.id > binding);
        let alternate_serialization = serde_json::to_string_pretty(&holder).unwrap();
        store
            .connection()
            .execute(
                "UPDATE events SET payload_json = ?1 WHERE id = ?2",
                rusqlite::params![alternate_serialization, first_gone.id],
            )
            .unwrap();
        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                binding,
                &holder,
                Some(&absent),
                None,
            )
            .unwrap(),
            GoneHolderWrite::Skipped
        );
        let repeated_gone = store.latest_session_holder_gone_event(id).unwrap().unwrap();
        assert_eq!(
            (repeated_gone.id, repeated_gone.ts),
            (first_gone.id, first_gone.ts)
        );

        let rebound = crate::session_holder::AgentProcess {
            pid: i64::MAX - 1,
            started: "Tue Oct 27 08:42:41 2026".into(),
            command: holder.command.clone(),
        };
        let rebound_binding = bind_holder(&mut store, id, &rebound);
        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                rebound_binding,
                &rebound,
                Some(&absent),
                None,
            )
            .unwrap(),
            GoneHolderWrite::Recorded
        );
        let rebound_gone = store.latest_session_holder_gone_event(id).unwrap().unwrap();
        assert!(rebound_gone.id > rebound_binding);
        assert_eq!(
            recorded_gone_since(&store, id, &rebound).unwrap(),
            Some(rebound_gone.ts)
        );
        assert_eq!(
            recorded_gone_since(&store, id, &holder).unwrap(),
            None,
            "the previous binding's gone evidence does not survive a rebind"
        );
    }

    #[test]
    fn gone_holder_recorder_preserves_unknown_live_and_unavailable_observations() {
        let (_dir, mut store, id, mut holder) = shared_holder_fixture();
        holder.pid = i64::MAX;
        holder.started = "Mon Oct 26 08:42:41 2026".into();
        let binding = bind_holder(&mut store, id, &holder);

        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                binding,
                &holder,
                Some(&crate::session_holder::ProcessTable::default()),
                Some(std::time::Instant::now() - std::time::Duration::from_millis(1)),
            )
            .unwrap(),
            GoneHolderWrite::Skipped,
            "an expired retirement deadline cannot start lease grace"
        );
        assert!(
            store
                .latest_session_holder_gone_event(id)
                .unwrap()
                .is_none()
        );

        assert_eq!(
            record_gone_holder_for_abandoned_session(&mut store, id, binding, &holder, None, None,)
                .unwrap(),
            GoneHolderWrite::Skipped,
            "an unavailable or failed process snapshot cannot start lease grace"
        );
        assert!(
            store
                .latest_session_holder_gone_event(id)
                .unwrap()
                .is_none()
        );

        let live = crate::session_holder::ProcessTable::parse(&format!(
            "{} 1 {} {}\n",
            holder.pid, holder.started, holder.command
        ));
        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                binding,
                &holder,
                Some(&live),
                None,
            )
            .unwrap(),
            GoneHolderWrite::Skipped,
            "a live exact holder must not be recorded gone"
        );
        assert!(
            store
                .latest_session_holder_gone_event(id)
                .unwrap()
                .is_none()
        );

        let rebound = crate::session_holder::AgentProcess {
            pid: i64::MAX - 1,
            started: "Tue Oct 27 08:42:41 2026".into(),
            command: holder.command.clone(),
        };
        bind_holder(&mut store, id, &rebound);
        let absent = crate::session_holder::ProcessTable::default();
        assert_eq!(
            record_gone_holder_for_abandoned_session(
                &mut store,
                id,
                binding,
                &holder,
                Some(&absent),
                None,
            )
            .unwrap(),
            GoneHolderWrite::Skipped,
            "the conditional write rejects a binding that changed after observation"
        );
        assert!(
            store
                .latest_session_holder_gone_event(id)
                .unwrap()
                .is_none()
        );

        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(id),
                Some("not-json"),
            )
            .unwrap();
        assert_eq!(
            crate::session_holder::recorded_holder_liveness(
                &store,
                id,
                &mut crate::session_holder::RecordedHolderProcessTable::default(),
                false,
            )
            .liveness,
            crate::session_holder::RecordedHolderLiveness::Unknown,
            "an unreadable binding remains unknown and cannot reach the recorder"
        );
        assert!(
            store
                .latest_session_holder_gone_event(id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn abandonment_shared_holder_needs_exact_persisted_gone_and_complete_absent_snapshot() {
        let (_dir, mut store, id, holder) = shared_holder_fixture();
        let absent = crate::session_holder::ProcessTable::default();
        let live = crate::session_holder::ProcessTable::parse(
            "3731 1 Fri Oct 23 08:42:41 2026 /opt/codex app-server --listen local\n",
        );
        assert_eq!(
            observe_holder_for_cleanup(&store, id, Some(&absent), 0, true)
                .unwrap()
                .0,
            HolderObservation::NoRecordedHolder
        );
        let mut wrong = holder.clone();
        wrong.started = "different start".into();
        store
            .append_event(
                crate::events::SESSION_HOLDER_GONE,
                Some(id),
                Some(&crate::events::session_holder_gone_payload(&wrong)),
            )
            .unwrap();
        assert_eq!(
            observe_holder_for_cleanup(&store, id, Some(&absent), 0, true)
                .unwrap()
                .0,
            HolderObservation::NoRecordedHolder
        );
        store
            .append_event(
                crate::events::SESSION_HOLDER_GONE,
                Some(id),
                Some(&crate::events::session_holder_gone_payload(&holder)),
            )
            .unwrap();
        let since = store
            .latest_session_holder_gone_event(id)
            .unwrap()
            .unwrap()
            .ts;
        assert_eq!(
            observe_holder_for_cleanup(&store, id, None, since, true)
                .unwrap()
                .0,
            HolderObservation::ProcessTableUnavailable
        );
        assert_eq!(
            observe_holder_for_cleanup(&store, id, Some(&live), since, true)
                .unwrap()
                .0,
            HolderObservation::NoRecordedHolder
        );
        let observation = observe_holder_for_cleanup(&store, id, Some(&absent), since, true)
            .unwrap()
            .0;
        assert_eq!(observation, HolderObservation::Gone { since });
        assert!(
            classify(false, &observation, Some(holder.pid), 0, since, policy())
                .1
                .holds
        );
        assert!(
            !classify(
                false,
                &observation,
                Some(holder.pid),
                0,
                since + policy().stale_grace_ms,
                policy()
            )
            .1
            .holds
        );
        let lease = store.claim_lease(id, "source.rs", None).unwrap();
        assert!(
            assess(
                &store,
                std::slice::from_ref(&lease),
                Some(&absent),
                since + policy().stale_grace_ms,
                policy()
            )
            .unwrap()[0]
                .liveness_evidence
                .holds
        );
        assert!(
            !assess_for_abandonment(
                &store,
                &[lease],
                Some(&absent),
                since + policy().stale_grace_ms,
                policy()
            )
            .unwrap()[0]
                .liveness_evidence
                .holds
        );
        // Rebinding even the same PID/start requires a newer gone event.
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(id),
                Some(&crate::events::session_holder_bound_payload(
                    &holder,
                    "registered",
                    None,
                )),
            )
            .unwrap();
        assert_eq!(
            observe_holder_for_cleanup(&store, id, Some(&absent), since, true)
                .unwrap()
                .0,
            HolderObservation::NoRecordedHolder
        );
    }

    /// A running holder that moved on holds only until the stale grace has
    /// run from its binding elsewhere. An unavailable process table and an
    /// unrecorded holder are never converted, and still hold.
    #[test]
    fn a_moved_on_running_holders_claim_holds_only_through_the_stale_grace() {
        let (_dir, mut store, id, holder) = shared_holder_fixture();
        // The shared-service fixture holder is not a task holder.
        let holder = crate::session_holder::AgentProcess {
            command: "orchestrating-agent".into(),
            ..holder
        };
        bind_holder(&mut store, id, &holder);
        let live = crate::session_holder::ProcessTable::parse(&format!(
            "{} 1 {} {}\n",
            holder.pid, holder.started, holder.command
        ));
        let lease = store.claim_lease(id, "source.rs", None).unwrap();
        let since = 1_000_000;
        let assess_at = |table: Option<&crate::session_holder::ProcessTable>, now: i64| {
            assess_for_abandonment_moved_on(
                &store,
                std::slice::from_ref(&lease),
                table,
                now,
                policy(),
                id,
                since,
            )
            .unwrap()
            .remove(0)
        };
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let inside = assess_at(Some(&live), since + policy().stale_grace_ms - 1);
        assert_eq!(inside.liveness_evidence.basis, "holder_moved_on");
        assert_eq!(inside.liveness_evidence.stale_since, Some(since));
        assert!(inside.liveness_evidence.holds);
        let past = assess_at(Some(&live), since + policy().stale_grace_ms);
        assert_eq!(past.liveness_evidence.basis, "holder_moved_on");
        assert!(!past.liveness_evidence.holds);
        drop(installed);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("lease_claim_ignored_holder_moved_on")
                .copied(),
            Some(1),
            "only the claim that stopped holding is counted"
        );

        // An unknown process table keeps the claim, whatever the evidence.
        let unknown = assess_at(None, since + policy().stale_grace_ms * 10);
        assert_eq!(unknown.liveness_evidence.basis, "process_table_unavailable");
        assert!(unknown.liveness_evidence.holds);
        // Ordinary (status, conflict) assessment never reads moved-on.
        let ordinary = assess(
            &store,
            std::slice::from_ref(&lease),
            Some(&live),
            since + policy().stale_grace_ms * 10,
            policy(),
        )
        .unwrap()
        .remove(0);
        assert_eq!(ordinary.liveness_evidence.basis, "holder_running");
        assert!(ordinary.liveness_evidence.holds);

        // A session with no recorded holder keeps its claim.
        let mut other = crate::BrokerStore::open(&_dir.path().join("other.db")).unwrap();
        let session = other
            .register_session(&crate::NewSession {
                worktree_path: "/tmp/unbound-moved-on".into(),
                branch: "agent/unbound-moved-on".into(),
                origin: crate::SessionOrigin::Adopted,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let unbound_lease = other.claim_lease(session.id, "source.rs", None).unwrap();
        let unbound = assess_for_abandonment_moved_on(
            &other,
            &[unbound_lease],
            Some(&live),
            since + policy().stale_grace_ms * 10,
            policy(),
            session.id,
            since,
        )
        .unwrap()
        .remove(0);
        assert_eq!(unbound.liveness_evidence.basis, "no_recorded_holder");
        assert!(unbound.liveness_evidence.holds);
    }

    #[test]
    fn a_running_holder_is_active_then_idle_and_always_holds() {
        let now = 100 * MINUTE;
        let (fresh, evidence) = classify(
            false,
            &HolderObservation::Running,
            Some(7),
            now - MINUTE,
            now,
            policy(),
        );
        assert_eq!(fresh, LeaseLiveness::Active);
        assert!(evidence.holds);
        let (quiet, evidence) = classify(
            false,
            &HolderObservation::Running,
            Some(7),
            now - 31 * MINUTE,
            now,
            policy(),
        );
        assert_eq!(quiet, LeaseLiveness::Idle);
        assert!(evidence.holds, "idle is informational and keeps the hold");
    }

    #[test]
    fn a_gone_holder_holds_until_the_grace_ends() {
        let since = 50 * MINUTE;
        let gone = HolderObservation::Gone { since };
        let (within, evidence) = classify(false, &gone, Some(7), 0, since + MINUTE, policy());
        assert_eq!(within, LeaseLiveness::Stale);
        assert!(evidence.holds);
        assert_eq!(evidence.stale_since, Some(since));
        assert_eq!(evidence.grace_ends_at, Some(since + 15 * MINUTE));
        let (past, evidence) = classify(false, &gone, Some(7), 0, since + 15 * MINUTE, policy());
        assert_eq!(past, LeaseLiveness::Stale);
        assert!(
            !evidence.holds,
            "past the grace a stale lease no longer holds"
        );
    }

    #[test]
    fn task_lease_expiry_has_its_own_basis_and_stale_grace() {
        let expired_at = 50 * MINUTE;
        let expired = HolderObservation::TaskLeaseExpired { since: expired_at };
        let (within, evidence) =
            classify(false, &expired, Some(7), 0, expired_at + MINUTE, policy());
        assert_eq!(within, LeaseLiveness::Stale);
        assert_eq!(evidence.basis, "task_lease_expired");
        assert_eq!(evidence.stale_since, Some(expired_at));
        assert_eq!(evidence.grace_ends_at, Some(expired_at + 15 * MINUTE));
        assert!(evidence.holds);

        let (past, evidence) = classify(
            false,
            &expired,
            Some(7),
            0,
            expired_at + 15 * MINUTE,
            policy(),
        );
        assert_eq!(past, LeaseLiveness::Stale);
        assert_eq!(evidence.basis, "task_lease_expired");
        assert!(!evidence.holds);
    }

    #[test]
    fn unknown_liveness_is_never_treated_as_dead() {
        for observation in [
            HolderObservation::NoRecordedHolder,
            HolderObservation::ProcessTableUnavailable,
        ] {
            let (liveness, evidence) =
                classify(false, &observation, None, 0, i64::MAX / 2, policy());
            assert_eq!(liveness, LeaseLiveness::Unknown);
            assert!(evidence.holds, "{observation:?} must keep the hold");
        }
    }

    #[test]
    fn a_released_lease_is_released_whatever_the_holder() {
        let (liveness, evidence) =
            classify(true, &HolderObservation::Running, Some(7), 0, 0, policy());
        assert_eq!(liveness, LeaseLiveness::Released);
        assert!(!evidence.holds);
    }

    #[test]
    fn ambiguous_configuration_keeps_gone_leases_blocking() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join(".aethyme");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.toml"),
            "[leases]\nstale_grace_minutes = 360\n",
        )
        .unwrap();
        std::fs::write(
            config.join("config.yaml"),
            "leases:\n  stale_grace_minutes: 0\n",
        )
        .unwrap();

        let policy = LeaseLivenessPolicy::load(root.path());
        assert_eq!(policy.stale_grace_ms, i64::MAX);
        let (_, evidence) = classify(
            false,
            &HolderObservation::Gone { since: 0 },
            Some(7),
            0,
            i64::MAX / 2,
            policy,
        );
        assert!(evidence.holds);
    }

    #[test]
    fn config_keys_set_the_thresholds_and_bad_values_keep_defaults() {
        let policy = LeaseLivenessPolicy::from_config_text(
            "[leases]\nidle_minutes = 5\nstale_grace_minutes = 0\n",
        );
        assert_eq!(policy.idle_ms, 5 * MINUTE);
        assert_eq!(policy.stale_grace_ms, 0);
        let fallback = LeaseLivenessPolicy::from_config_text(
            "[leases]\nidle_minutes = -1\nstale_grace_minutes = \"x\"\n",
        );
        assert_eq!(fallback, LeaseLivenessPolicy::default());
        assert_eq!(
            LeaseLivenessPolicy::from_config_text("not toml ["),
            LeaseLivenessPolicy::default()
        );
    }

    /// A holder whose recorded start predates the boot is gone since the
    /// boot; an unknown boot, a holder started after it, and a start text the
    /// broker cannot read exactly keep the first sighting.
    #[cfg(unix)]
    #[test]
    fn a_holder_started_before_the_boot_is_gone_since_the_boot() {
        let holder = crate::session_holder::AgentProcess {
            pid: 1,
            started: "Mon Jan 1 00:00:00 2024".into(),
            command: "fixture-agent".into(),
        };
        let started = crate::session_holder::lstart_epoch_ms(&holder.started).unwrap();
        let boot = started + 2 * LSTART_AMBIGUITY_MS + crate::host_boot::PRE_BOOT_MARGIN_MS;
        let now = boot + 20 * MINUTE;
        assert_eq!(gone_since_anchored_to_boot(&holder, now, Some(boot)), boot);
        let (_, evidence) = classify(
            false,
            &HolderObservation::Gone { since: boot },
            Some(1),
            0,
            now,
            policy(),
        );
        assert!(!evidence.holds, "the grace ended 15 minutes after the boot");
        assert_eq!(gone_since_anchored_to_boot(&holder, now, None), now);
        assert_eq!(
            gone_since_anchored_to_boot(&holder, now, Some(started)),
            now,
            "a holder started after the boot keeps its first sighting"
        );
        let localized = crate::session_holder::AgentProcess {
            started: "lun. 1 janv. 00:00:00 2024".into(),
            ..holder.clone()
        };
        assert_eq!(
            gone_since_anchored_to_boot(&localized, now, Some(boot)),
            now
        );
    }

    #[test]
    fn only_a_stale_lease_that_no_longer_holds_is_released_by_grace() {
        let view = |session_id, liveness, holds| LeaseLivenessView {
            lease_id: session_id,
            session_id,
            path: "src/owned.rs".into(),
            kind: crate::LeaseKind::Explicit,
            liveness,
            liveness_evidence: LeaseLivenessEvidence {
                basis: "holder_gone",
                holder_pid: None,
                last_activity_at: 0,
                stale_since: None,
                grace_ends_at: None,
                holds,
            },
        };

        let released = released_by_grace(&[
            view(1, LeaseLiveness::Stale, true),
            view(2, LeaseLiveness::Stale, false),
            view(3, LeaseLiveness::Released, false),
        ]);

        assert_eq!(
            released,
            std::collections::HashSet::from([2]),
            "only a stale lease past its hold is released by grace"
        );
    }

    #[test]
    fn a_live_holder_is_never_recorded_gone_and_a_gone_one_only_once() {
        let (_dir, mut store, id, holder) = shared_holder_fixture();
        let alive = crate::session_holder::ProcessTable::parse(&format!(
            "{} 1 {} {}\n",
            holder.pid, holder.started, holder.command
        ));
        assert!(alive.is_alive(&holder), "the fixture's table holds it");
        let gone_events = |store: &crate::BrokerStore| {
            store
                .events_after(0, i64::MAX)
                .unwrap()
                .into_iter()
                .filter(|event| event.kind == crate::events::SESSION_HOLDER_GONE)
                .count()
        };

        let recorded = record_gone_holders(&mut store, &[id], &alive).unwrap();
        assert_eq!(recorded, Vec::<i64>::new(), "a live holder is not gone");
        assert_eq!(gone_events(&store), 0);

        let gone = crate::session_holder::ProcessTable::default();
        assert_eq!(
            record_gone_holders(&mut store, &[id], &gone).unwrap(),
            vec![id]
        );
        assert_eq!(
            record_gone_holders(&mut store, &[id], &gone).unwrap(),
            Vec::<i64>::new(),
            "the first sighting stands"
        );
        assert_eq!(gone_events(&store), 1);
    }
}

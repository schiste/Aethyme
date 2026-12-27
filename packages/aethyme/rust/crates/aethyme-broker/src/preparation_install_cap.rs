//! A host-wide cap on concurrent preparation installs.
//!
//! Every repository's `submit prepare` runs its install steps holding one
//! unit of a single host capacity pool in the host-resource database, so a
//! host never runs more installs at once than it can afford, whatever the
//! number of repositories or sessions. Waiters are served in arrival order by
//! the coordinator's durable wait queue, and admission also follows the
//! host's memory pressure.
//!
//! The limit must be the same for every holder of the pool (the coordinator
//! refuses a request whose limit differs from an active holder's). So a
//! request always adopts the limit of the pool's active holders; with none
//! active it uses `[installs] max_concurrent` in `<host state>/preparation.toml`
//! or a default derived from the CPU count and physical memory. The default
//! is persisted in host state and reused, recomputed only while no install
//! holds the pool and the host facts changed, because two callers (one
//! sandboxed, one not) can see different CPU counts or no memory size. Free
//! memory, which changes from one request to the next, is followed through
//! the pool's memory-pressure admission instead of the limit.
//!
//! A preparation started from inside a preparation step finds its parent's
//! slot in [`PARENT_SLOT_ENV`] and runs under it instead of waiting for a
//! second slot, which at limit 1 would wait on itself.
//!
//! The slot is acquired after the repository's shared-cache lease (a holder of
//! the slot never waits for a cache lease, so the two cannot deadlock) and is
//! held only while install steps run.
//!
//! An install known to be short may take the separate one-unit pool in
//! [`lane`] instead of queueing here.

use crate::resources::CapacityPressure;
use crate::{
    HostResourceCoordinator, HostResourceError, HostResourceGrant, HostResourceKind,
    HostResourceRequest, HostResourceRequirement,
};
pub use lane::InstallLane;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

#[path = "preparation_install_cap/acquire.rs"]
mod acquire;
#[path = "preparation_install_cap/configured_limit.rs"]
mod configured_limit;
#[path = "preparation_install_cap/holders.rs"]
mod holders;
#[path = "preparation_install_lane.rs"]
pub(crate) mod lane;
#[path = "preparation_install_cap/limit.rs"]
mod limit;
#[path = "preparation_install_cap/persisted_limit.rs"]
mod persisted_limit;
#[path = "preparation_install_cap/slot.rs"]
mod slot;
#[path = "preparation_install_cap/slot_release.rs"]
mod slot_release;

pub(crate) use acquire::InstallSlotError;
pub(crate) use acquire::acquire_install_slot;
use acquire::elapsed_ms;
pub(crate) use configured_limit::configured_limit;
pub(crate) use configured_limit::default_install_limit;
#[cfg(test)]
pub(crate) use configured_limit::parse_install_limit;
use holders::active_install_lease;
pub(crate) use holders::active_pool_limit;
pub(crate) use holders::install_holders;
pub(crate) use holders::install_slot_request;
pub(crate) use limit::HostFacts;
pub(crate) use limit::PersistedDefault;
pub(crate) use limit::choose_limit;
use persisted_limit::read_persisted_default;
use persisted_limit::write_persisted_default;
pub(crate) use slot::InstallSlot;
use slot::InstallSlotRequest;
pub(crate) use slot_release::InstallSlotRefusal;
use slot_release::is_zero;

/// The host capacity pool every ordinary preparation install draws one unit
/// from.
pub(crate) const INSTALL_POOL: &str = "aethyme-prepare-installs";

/// The host-state file holding `[installs] max_concurrent`.
pub(crate) const INSTALL_CAP_FILE: &str = "preparation.toml";

/// The most installs any default or configuration admits at once.
pub(crate) const INSTALL_CAP_MAX: u32 = 64;

/// Lease lifetime; the preparation heartbeat renews it while steps run.
///
/// Five minutes, not 30 seconds: the heartbeat renews every ten, but on a
/// loaded host (many preparations at once, a stalled disk, a busy host-resource
/// database) one renewal can slip past a 30-second lifetime. The lease is then
/// quarantined, every later renewal fails, and the install carries on holding a
/// slot the pool no longer counts as its own (574 failed renewals in 35
/// preparations on the busiest repository over one week, all in load storms).
/// A holder that dies is reclaimed by its process id, not by the lifetime, so a
/// longer lifetime strands nothing.
pub(crate) const INSTALL_SLOT_TTL_SECONDS: u64 = 300;

/// Set in every preparation step's environment to the lease id of the slot
/// the step runs under, so a nested preparation reuses it.
pub(crate) const PARENT_SLOT_ENV: &str = "AETHYME_PREPARE_INSTALL_SLOT";

/// The host-state file persisting the chosen default limit.
pub(crate) const DEFAULT_LIMIT_FILE: &str = "preparation-install-limit.json";

/// Physical memory budgeted per concurrent install by the default.
const DEFAULT_BYTES_PER_INSTALL: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallCapFile {
    #[serde(default)]
    installs: InstallCapSection,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallCapSection {
    max_concurrent: Option<u32>,
}

/// Where the host's install limit came from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallCapSource {
    /// `[installs] max_concurrent` in `<host state>/preparation.toml`.
    Configured,
    /// Derived from the CPU count and physical memory (persisted).
    Default,
    /// The limit of the installs already holding the pool.
    ActivePool,
    /// No slot was taken: a parent preparation's slot covers this one.
    ParentSlot,
    /// The fixed limit of the short lane.
    ShortLane,
}

/// What the install slot did for one preparation.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InstallSlotReport {
    pub limit: u32,
    pub limit_source: InstallCapSource,
    /// Which pool the slot is in.
    pub lane: InstallLane,
    /// Time spent waiting for the slot.
    pub wait_ms: u64,
    /// Install leases active when the slot was granted, this one excluded.
    pub other_holders: usize,
    /// Why the configured limit was not used: an unreadable file, or active
    /// installs holding the pool under another limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration_warning: Option<String>,
    /// Slot renewals that failed while steps ran; the install continued.
    #[serde(skip_serializing_if = "is_zero")]
    pub renewal_failures: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_limit_follows_cpus_and_memory() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(default_install_limit(12, Some(64 * GIB)), 6);
        assert_eq!(default_install_limit(12, Some(16 * GIB)), 4);
        assert_eq!(default_install_limit(1, Some(64 * GIB)), 1);
        assert_eq!(default_install_limit(8, Some(GIB)), 1);
        assert_eq!(default_install_limit(8, None), 4);
        assert_eq!(
            default_install_limit(1024, Some(1024 * GIB)),
            INSTALL_CAP_MAX
        );
    }

    #[test]
    fn the_configured_limit_is_validated() {
        assert_eq!(parse_install_limit(""), Ok(None));
        assert_eq!(parse_install_limit("[installs]\n"), Ok(None));
        assert_eq!(
            parse_install_limit("[installs]\nmax_concurrent = 3\n"),
            Ok(Some(3))
        );
        assert!(parse_install_limit("[installs]\nmax_concurrent = 0\n").is_err());
        assert!(parse_install_limit("[installs]\nmax_concurrent = 65\n").is_err());
        assert!(parse_install_limit("[installs]\nunknown = 1\n").is_err());
    }

    #[test]
    fn a_configured_file_is_read_and_a_broken_one_counts_as_unset() {
        let host = tempfile::tempdir().unwrap();
        assert_eq!(configured_limit(Some(host.path())), (None, None));
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 2\n",
        )
        .unwrap();
        assert_eq!(configured_limit(Some(host.path())), (Some(2), None));
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 0\n",
        )
        .unwrap();
        let (limit, warning) = configured_limit(Some(host.path()));
        assert_eq!(limit, None);
        assert!(warning.unwrap().contains("max_concurrent"));
    }

    #[test]
    fn the_active_pool_limit_always_wins_and_a_default_is_persisted_and_reused() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let full = HostFacts {
            cpus: 12,
            memory_bytes: Some(64 * GIB),
        };
        let sandboxed = HostFacts {
            cpus: 2,
            memory_bytes: None,
        };
        // Active holders decide; a differing configured value waits for them.
        let choice = choose_limit(Some(2), Some(6), None, full);
        assert_eq!(
            (choice.limit, choice.source),
            (6, InstallCapSource::ActivePool)
        );
        assert!(choice.warning.unwrap().contains("applies once"));
        assert_eq!(choose_limit(None, Some(3), None, sandboxed).limit, 3);
        // No holder: configuration, then the default, which is persisted.
        assert_eq!(choose_limit(Some(2), None, None, full).limit, 2);
        let first = choose_limit(None, None, None, full);
        assert_eq!(first.limit, 6);
        let persisted = first.persist.unwrap();
        // A sandboxed caller with partial facts reuses it instead of 1.
        let reused = choose_limit(None, None, Some(persisted), sandboxed);
        assert_eq!((reused.limit, reused.persist), (6, None));
        // Same facts: reused. Changed, complete facts with no holder: recomputed.
        assert_eq!(
            choose_limit(None, None, Some(persisted), full).persist,
            None
        );
        let smaller = HostFacts {
            cpus: 4,
            memory_bytes: Some(64 * GIB),
        };
        let recomputed = choose_limit(None, None, Some(persisted), smaller);
        assert_eq!(recomputed.limit, 2);
        assert!(recomputed.persist.is_some());
    }

    #[test]
    fn slots_are_capped_host_wide_and_a_refusal_names_holders_and_a_next_action() {
        let host = tempfile::tempdir().unwrap();
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 1\n",
        )
        .unwrap();
        let db = host.path().join("host-resources.sqlite3");
        let worktree = host.path().join("checkout");
        let acquire = |repository: &str, session: i64, parent: Option<&str>| {
            acquire_install_slot(
                &db,
                Some(host.path()),
                repository,
                session,
                &worktree,
                Duration::ZERO,
                parent,
                false,
                || Ok(()),
            )
            .map_err(expect_slot_refusal)
        };
        let (mut slot, report) = acquire("repository-a", 1, None).unwrap();
        assert_eq!(report.limit, 1);
        assert_eq!(report.limit_source, InstallCapSource::Configured);
        assert_eq!(report.other_holders, 0);
        let refusal = match acquire("repository-b", 2, None) {
            Ok(_) => panic!("a second install must wait for the only slot"),
            Err(refusal) => refusal,
        };
        assert_eq!((refusal.holders, refusal.limit), (1, 1));
        assert!(refusal.timed_out, "{refusal:?}");
        let next = refusal.next_action(2);
        assert!(
            next.contains("--session 2") && next.contains("max_concurrent"),
            "{next}"
        );

        // A nested preparation reuses its parent's slot at limit 1.
        let parent = slot.lease_id().unwrap().to_owned();
        let (nested, nested_report) = acquire("repository-a", 3, Some(&parent)).unwrap();
        assert_eq!(nested_report.limit_source, InstallCapSource::ParentSlot);
        assert_eq!(nested.lease_id(), None);
        drop(nested);
        assert!(slot.renew_best_effort(), "the parent's slot is still held");

        // A configured limit changed while a holder is active is adopted
        // from the pool for this run, with a warning, not refused.
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 2\n",
        )
        .unwrap();
        let refusal = match acquire("repository-b", 4, None) {
            Ok(_) => panic!("the only slot of the active pool is still held"),
            Err(refusal) => refusal,
        };
        assert_eq!(refusal.limit, 1, "{refusal:?}");
        assert!(
            refusal.timed_out,
            "an adopted limit waits, never mismatches: {refusal:?}"
        );
        slot.release();
    }

    fn lose_lease(db: &Path, slot: &InstallSlot) {
        let grant = slot.grant.clone().unwrap();
        HostResourceCoordinator::open(db)
            .unwrap()
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
    }

    fn expect_slot_refusal(error: InstallSlotError) -> InstallSlotRefusal {
        match error {
            InstallSlotError::Refused(refusal) => refusal,
            InstallSlotError::Cache(error) => panic!("unexpected cache error: {error}"),
        }
    }

    fn acquire_for(
        host: &Path,
        db: &Path,
        repository: &str,
        session: i64,
    ) -> Result<(InstallSlot, InstallSlotReport), InstallSlotRefusal> {
        acquire_install_slot(
            db,
            Some(host),
            repository,
            session,
            &host.join("checkout"),
            Duration::ZERO,
            None,
            false,
            || Ok(()),
        )
        .map_err(expect_slot_refusal)
    }

    #[test]
    fn a_failed_renewal_does_not_stop_the_install() {
        let host = tempfile::tempdir().unwrap();
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 1\n",
        )
        .unwrap();
        let db = host.path().join("host-resources.sqlite3");
        let (mut slot, _) = acquire_for(host.path(), &db, "repository-a", 1).unwrap();
        lose_lease(&db, &slot);
        // Another install takes the only unit: nothing can replace the lost
        // lease, and the install still carries on.
        let (_other, _) = acquire_for(host.path(), &db, "repository-b", 2).unwrap();
        assert!(!slot.renew_best_effort());
        assert!(!slot.renew_best_effort());
    }

    #[test]
    fn a_lost_lease_is_replaced_by_a_counted_slot() {
        let host = tempfile::tempdir().unwrap();
        std::fs::write(
            host.path().join(INSTALL_CAP_FILE),
            "[installs]\nmax_concurrent = 1\n",
        )
        .unwrap();
        let db = host.path().join("host-resources.sqlite3");
        let (mut slot, _) = acquire_for(host.path(), &db, "repository-a", 1).unwrap();
        let lost = slot.lease_id().unwrap().to_owned();
        lose_lease(&db, &slot);
        assert!(slot.renew_best_effort(), "the slot is held again");
        assert_ne!(slot.lease_id().unwrap(), lost);
        // The new lease is counted: at limit 1 nobody else is admitted.
        let refusal = match acquire_for(host.path(), &db, "repository-b", 2) {
            Ok(_) => panic!("the replacement must occupy the only slot"),
            Err(refusal) => refusal,
        };
        assert!(refusal.timed_out, "{refusal:?}");
        assert!(slot.renew_best_effort(), "and it renews normally");
    }

    #[test]
    fn a_slot_outlives_a_heartbeat_that_stalls_for_minutes() {
        // The heartbeat renews every ten seconds; a loaded host has stalled
        // it past 30 seconds, which quarantined the lease for good.
        let request = install_slot_request("repository-a", 1, Path::new("/checkout"), 4);
        assert!(request.ttl_seconds >= 120, "{}", request.ttl_seconds);
        assert_eq!(request.ttl_seconds, INSTALL_SLOT_TTL_SECONDS);
    }
}

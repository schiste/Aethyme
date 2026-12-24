//! Keep a preparation's shared-cache lease alive from a thread of its own.
//!
//! The lease lives [`super::PREPARATION_LEASE_TTL_SECONDS`] and used to be
//! renewed only by the step heartbeat, which runs while a step's command
//! runs, and by the output-sharing pass. Nothing renewed it while the
//! preparing thread did anything else: the guarded-exec census before and
//! after each step (`git status` of the checkout), the free-space checks and
//! the record writes. On a saturated worktree volume those took minutes (on
//! the busiest repository on 2026-12-12, a precheck census of up to 205 s
//! and a postcheck census of up to 84 s, against the lifetime of 30 s it
//! had then). The host
//! then quarantined the lease, every later renewal failed, and the output
//! pass stopped at its first renewal with "the shared-cache lease could not
//! be renewed": 193 of 193 preparations whose lease was quarantined shared
//! nothing, so each kept a private copy of its outputs on the volume that
//! was already saturated.
//!
//! The keeper renews from its own thread with its own connection, so no
//! work on the preparing thread can starve it. It holds no more authority
//! than the preparation already has: a dead holder is still reclaimed by its
//! process id, and a lease that is no longer active (released, or
//! quarantined anyway) is left alone.

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::{HostResourceCoordinator, HostResourceError, HostResourceGrant};

/// What the keeper did, for the preparation's metric.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeeperReport {
    pub(crate) renewals: u64,
    pub(crate) failures: u64,
    /// The lease stopped being active (released or quarantined) while kept.
    pub(crate) stopped_inactive: bool,
}

/// A running keeper. Stopping it, or dropping it, joins its thread.
pub(crate) struct LeaseKeeper {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<KeeperReport>>,
}

#[cfg(test)]
static TEST_INTERVAL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Test hook: renew every `interval` instead of at the usual interval.
#[cfg(test)]
pub(crate) fn set_test_interval(interval: Duration) {
    TEST_INTERVAL_MS.store(
        u64::try_from(interval.as_millis()).unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::SeqCst,
    );
}

fn interval_for(ttl_seconds: u64) -> Duration {
    #[cfg(test)]
    {
        let override_ms = TEST_INTERVAL_MS.load(std::sync::atomic::Ordering::SeqCst);
        if override_ms > 0 {
            return Duration::from_millis(override_ms);
        }
    }
    Duration::from_secs((ttl_seconds / 3).max(1)).min(super::PREPARATION_RENEWAL_INTERVAL)
}

impl LeaseKeeper {
    /// Renew `grant` in the host resource database at `db_path` until
    /// stopped: every third of `ttl_seconds`, and at least every
    /// [`super::PREPARATION_RENEWAL_INTERVAL`].
    pub(crate) fn start(db_path: PathBuf, grant: HostResourceGrant, ttl_seconds: u64) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let interval = interval_for(ttl_seconds);
        // Spans are thread-local: record the keeper's into the command's.
        let recorder = crate::phase_telemetry::active();
        let thread = std::thread::Builder::new()
            .name("prepare-lease-keeper".into())
            .spawn(move || {
                let _telemetry = recorder.map(crate::phase_telemetry::install);
                keep(&db_path, &grant, ttl_seconds, interval, &stopped)
            })
            .ok();
        if thread.is_none() {
            crate::phase_telemetry::add("prepare_lease_keeper_unavailable", Duration::ZERO);
        }
        Self {
            stop: Some(stop),
            thread,
        }
    }

    /// Stop renewing and say what was done.
    pub(crate) fn stop(mut self) -> KeeperReport {
        self.join()
    }

    fn join(&mut self) -> KeeperReport {
        drop(self.stop.take());
        self.thread
            .take()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for LeaseKeeper {
    fn drop(&mut self) {
        self.join();
    }
}

fn keep(
    db_path: &std::path::Path,
    grant: &HostResourceGrant,
    ttl_seconds: u64,
    interval: Duration,
    stopped: &mpsc::Receiver<()>,
) -> KeeperReport {
    let mut report = KeeperReport::default();
    let mut coordinator: Option<HostResourceCoordinator> = None;
    // Any message or a dropped sender ends the loop.
    while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(interval) {
        let _span = crate::phase_telemetry::span("prepare_lease_keeper_renew");
        if coordinator.is_none() {
            coordinator = HostResourceCoordinator::open(db_path).ok();
        }
        let Some(open) = coordinator.as_mut() else {
            report.failures += 1;
            crate::phase_telemetry::add("prepare_lease_keeper_renew_failed", Duration::ZERO);
            continue;
        };
        match open.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            ttl_seconds,
        ) {
            Ok(_) => report.renewals += 1,
            Err(HostResourceError::RequestNotActive { state, .. }) => {
                // Released by the preparation, or quarantined despite the
                // keeper: renewing again would fail the same way.
                if state != "released" {
                    report.failures += 1;
                    crate::phase_telemetry::add(
                        "prepare_lease_keeper_lease_inactive",
                        Duration::ZERO,
                    );
                }
                report.stopped_inactive = true;
                break;
            }
            Err(_) => {
                report.failures += 1;
                crate::phase_telemetry::add("prepare_lease_keeper_renew_failed", Duration::ZERO);
                // A fresh connection next time, in case this one is wedged.
                coordinator = None;
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostResourceRequest;
    use std::time::Instant;

    fn grant(coordinator: &mut HostResourceCoordinator, ttl_seconds: u64) -> HostResourceGrant {
        coordinator
            .acquire(&HostResourceRequest {
                schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: format!("keeper-{}", std::process::id()),
                repository: "repo".into(),
                worktree_fingerprint: "worktree".into(),
                run_id: "prepare-keeper".into(),
                ttl_seconds,
                holder_pid: Some(std::process::id()),
                resources: vec![super::super::preparation_cache_users("repo", 15)],
            })
            .unwrap()
    }

    fn expires_at(db: &std::path::Path, lease_id: &str) -> i64 {
        HostResourceCoordinator::open(db)
            .unwrap()
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == lease_id)
            .unwrap()
            .expires_at
    }

    /// The preparing thread renews nothing while it is busy (here: asleep,
    /// as it is inside a minutes-long census); the keeper must keep pushing
    /// the expiry forward meanwhile, or the host quarantines the lease.
    #[test]
    fn the_keeper_renews_while_the_preparing_thread_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("host-resources.db");
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let held = grant(&mut coordinator, 15);
        let before = expires_at(&db, &held.lease.lease_id);
        set_test_interval(Duration::from_millis(50));

        let keeper = LeaseKeeper::start(db.clone(), held.clone(), 15);
        let deadline = Instant::now() + Duration::from_secs(5);
        while expires_at(&db, &held.lease.lease_id) <= before + 100 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let report = keeper.stop();

        assert!(
            expires_at(&db, &held.lease.lease_id) > before + 100,
            "the keeper never renewed the lease: {report:?}"
        );
        assert!(report.renewals > 0, "{report:?}");
        assert_eq!(report.failures, 0, "{report:?}");
    }

    /// Once the preparation releases its lease the keeper stops quietly: a
    /// released lease is not a failure and is never renewed back.
    #[test]
    fn the_keeper_stops_quietly_once_the_lease_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("host-resources.db");
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let held = grant(&mut coordinator, 15);
        set_test_interval(Duration::from_millis(50));
        let keeper = LeaseKeeper::start(db.clone(), held.clone(), 15);
        coordinator
            .release(
                &held.lease.lease_id,
                held.lease.generation,
                &held.ownership_token,
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let report = keeper.stop();
        assert!(report.stopped_inactive, "{report:?}");
        assert_eq!(report.failures, 0, "{report:?}");
    }
}

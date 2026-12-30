//! Durable arrival order for host-resource waits.
//!
//! A request that meets ordinary contention while it is willing to wait
//! records one row in `resource_waiters`. Every later admission decision made
//! by a current binary respects those rows:
//!
//! **What a waiter reserves.** A waiter reserves a pool or key only once that
//! resource has itself been contended for it (the pool did not fit, the key
//! was held, or an earlier waiter's reservation was in the way). Resources in
//! its bundle that were free stay usable by others. A reservation is sticky
//! for the rest of the wait, so a resource cannot slip back and forth between
//! reserved and taken. If any current conflict is on something the queue does
//! not manage (a TCP port), the waiter reserves nothing for that attempt: it
//! keeps its place in line but holds no pool or key against anyone while it
//! could not run anyway.
//!
//! **Admission.** A request may be granted only if, for every pool it demands,
//! the pool has room for what is allocated plus the units reserved by every
//! earlier live waiter, plus its own (against the smallest limit any of them
//! declared), and it takes no key an earlier live waiter has reserved.
//!
//! **Passing.** Units reserved for a waiter that cannot start yet would sit
//! idle. A request may take them when every earlier waiter W on the pool still
//! fits beside it and beside the running leases already granted past W, which
//! `resource_queue_passes` records. It must also fit now, and host memory must
//! be normal: under pressure a pool admits less, so W may need it empty.
//!
//! Requests that do not wait are ordered after every live waiter.
//!
//! **Starvation freedom** (for bundles of pools and keys). The oldest live
//! waiter W has nobody ahead, so the queue never gates it. While W is not
//! granted, some resource of its bundle is contended and becomes reserved;
//! reservations only accumulate, so after at most one event per resource in
//! its bundle every resource that blocks W is reserved. From then on the leases
//! granted past W on a pool, counted together, always leave room for W, so
//! only the leases that were there before can keep it out, and a reserved key
//! is not granted to anyone else. Holders end in finite time (release, TTL expiry, or
//! reclaim of a dead holder), so W is granted; the next waiter becomes the
//! oldest, and by induction every waiter is served. A bundle that also needs a
//! TCP port is outside this guarantee while the port is short, because the
//! operating system, not the store, decides when a port frees.
//!
//! **Order** is the row's `AUTOINCREMENT` ticket alone, so a wall-clock step
//! cannot reorder the queue; a waiter whose row was reaped while it still
//! polled re-enters with its original ticket.
//!
//! Waiter rows are advisory to older binaries, which neither read nor write
//! them. The table is created additively with `CREATE TABLE IF NOT EXISTS` and
//! the host store version is unchanged, so older binaries keep opening it.

use super::*;

mod conflicts;
mod demands;
mod inventory;
mod passing;
mod registration;
mod report_types;
mod reservation;
mod waiter;
mod waiter_shares;
mod waiters;

pub(super) use conflicts::queue_conflicts;
pub(super) use conflicts::queue_report;
use demands::allocated_units;
pub(super) use demands::request_demands;
use demands::requirement_key_for;
pub(super) use demands::split_queue;
pub(crate) use inventory::describe_queue;
pub(super) use inventory::waiter_inventory;
pub(super) use registration::delete_waiter;
pub(super) use registration::record_skips;
pub(super) use registration::register_waiter;
pub use report_types::HostResourceQueueHolder;
pub use report_types::HostResourceQueueReport;
pub use report_types::HostResourceQueueStanding;
pub use report_types::HostResourceWaitStats;
pub use report_types::HostResourceWaiter;
pub use report_types::HostResourceWaiterDemand;
pub(super) use report_types::WaitRegistration;
pub(super) use reservation::contended_demands;
pub(super) use reservation::next_reservation;
pub(super) use reservation::registration_needs_write;
pub(super) use waiter::QueuedWaiter;
pub(super) use waiters::live_waiters;
#[cfg(test)]
pub(super) use waiters::load_waiters;
pub(super) use waiters::reap_dead_waiters;
pub(super) use waiters::waiters_table_exists;

pub(super) const RESOURCE_WAITER_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS resource_waiters (
 ticket INTEGER PRIMARY KEY AUTOINCREMENT,
 request_id TEXT NOT NULL UNIQUE,
 request_digest TEXT NOT NULL,
 repository TEXT NOT NULL,
 run_id TEXT NOT NULL,
 waiter_pid INTEGER,
 demands TEXT NOT NULL,
 reserved TEXT NOT NULL DEFAULT '[]',
 enqueued_at INTEGER NOT NULL,
 deadline_at INTEGER NOT NULL,
 heartbeat_at INTEGER NOT NULL,
 times_skipped INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS resource_queue_passes (
 ticket INTEGER NOT NULL,
 lease_id TEXT NOT NULL,
 PRIMARY KEY (ticket, lease_id)
);
"#;

pub(super) const QUEUE_REPORT_SCHEMA: &str = "aethyme.host-resource-queue/v1";

/// A live waiter refreshes its heartbeat at least this often while it polls.
const WAITER_HEARTBEAT_REFRESH_MS: i64 = 30_000;

/// A waiter whose heartbeat is this old is treated as gone even when its PID
/// still answers (PID reuse) and its own deadline has not passed.
pub(super) const WAITER_STALE_MS: i64 = 120_000;

/// A row past its own deadline by more than this is dead.
const WAITER_DEADLINE_GRACE_MS: i64 = 2_000;

/// Sleep granularity between cheap change checks (`PRAGMA data_version`).
pub(super) const POLL_TICK: std::time::Duration = std::time::Duration::from_millis(250);

/// The head of a queue retries as soon as the store changes, and at least
/// this often without a change, to observe time-based events such as expiry.
pub(super) const HEAD_POLL_MAX: std::time::Duration = std::time::Duration::from_secs(1);

/// Waiters behind the head retry at most this often on a store change.
pub(super) const TAIL_POLL_MIN: std::time::Duration = std::time::Duration::from_secs(1);

/// Upper bound of the backed-off retry interval behind the head.
pub(super) const TAIL_POLL_MAX: std::time::Duration = std::time::Duration::from_secs(5);

/// The queued part of a request: aggregated capacity per pool and exclusive
/// keys. Stored as JSON on the waiter row.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct WaiterDemand {
    pub kind: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, resource: HostResourceKind) -> HostResourceRequest {
        HostResourceRequest {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: id.into(),
            repository: "owner/repo".into(),
            worktree_fingerprint: "fingerprint".into(),
            run_id: format!("run-{id}"),
            ttl_seconds: 60,
            holder_pid: Some(std::process::id()),
            resources: vec![HostResourceRequirement {
                key: "slot".into(),
                resource,
            }],
        }
    }

    fn capacity(id: &str, units: u32) -> HostResourceRequest {
        request(
            id,
            HostResourceKind::Capacity {
                pool: "pool".into(),
                units,
                limit: 4,
                pressure: None,
            },
        )
    }

    fn key(id: &str, name: &str) -> HostResourceRequest {
        request(id, HostResourceKind::ExclusiveKey { name: name.into() })
    }

    fn registration() -> WaitRegistration {
        WaitRegistration {
            pid: i64::from(std::process::id()),
            deadline_at: now_ms() + 600_000,
            ticket: None,
            enqueued_at: None,
        }
    }

    /// One waiting attempt that must be refused; returns its standing.
    fn contended(
        coordinator: &mut HostResourceCoordinator,
        request: &HostResourceRequest,
    ) -> HostResourceQueueReport {
        let attempt = coordinator
            .acquire_attempt(request, false, Some(&registration()), now_ms())
            .unwrap();
        let Err(conflict) = attempt.result else {
            panic!("{} must wait", request.request_id);
        };
        assert_eq!(conflict.code, "resource_contention");
        attempt.queue
    }

    fn granted(
        coordinator: &mut HostResourceCoordinator,
        request: &HostResourceRequest,
    ) -> HostResourceGrant {
        match coordinator
            .acquire_attempt(request, false, Some(&registration()), now_ms())
            .unwrap()
            .result
        {
            Ok(grant) => grant,
            Err(conflict) => panic!(
                "{} must be granted: {}",
                request.request_id, conflict.message
            ),
        }
    }

    fn release(coordinator: &mut HostResourceCoordinator, grant: &HostResourceGrant) {
        coordinator
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
    }

    fn waiter_rows(coordinator: &HostResourceCoordinator) -> Vec<String> {
        load_waiters(&coordinator.conn)
            .unwrap()
            .into_iter()
            .map(|waiter| waiter.request_id)
            .collect()
    }

    fn conflict_reason(error: HostResourceError) -> String {
        match error {
            HostResourceError::Conflict {
                code, conflicts, ..
            } => {
                assert_eq!(code, "resource_contention");
                conflicts
                    .into_iter()
                    .map(|conflict| conflict.reason)
                    .collect::<Vec<_>>()
                    .join("; ")
            }
            other => panic!("expected contention, got {other:?}"),
        }
    }

    fn reaped_pid() -> i64 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        i64::from(pid)
    }

    #[test]
    fn full_pool_request_that_arrived_first_is_granted_before_later_smaller_ones() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let holder = c.acquire(&capacity("holder", 2)).unwrap();
        let big = capacity("big", 4);
        let small = capacity("small", 2);

        let queue = contended(&mut c, &big);
        assert!(queue.queued);
        assert_eq!(queue.position, 0);
        // Two units are free, but taking them would delay the full-pool waiter.
        let reason = conflict_reason(c.acquire(&capacity("small-now", 2)).unwrap_err());
        assert!(
            reason.contains("reserved for 1 earlier waiting"),
            "{reason}"
        );
        let queue = contended(&mut c, &small);
        assert_eq!(queue.position, 1);
        assert_eq!(queue.resources[0].units_ahead, 4);

        release(&mut c, &holder);
        // The empty pool belongs to the earlier full-pool request.
        assert!(
            c.acquire_attempt(&small, false, Some(&registration()), now_ms())
                .unwrap()
                .result
                .is_err()
        );
        let big_grant = granted(&mut c, &big);
        assert_eq!(waiter_rows(&c), vec!["small".to_string()]);
        assert_eq!(
            load_waiters(&c.conn).unwrap()[0].times_skipped,
            0,
            "nothing passed the smaller waiter"
        );
        release(&mut c, &big_grant);
        granted(&mut c, &small);
        assert!(waiter_rows(&c).is_empty());
    }

    fn six(id: &str, units: u32) -> HostResourceRequest {
        bundle(id, vec![pool("slot", units, 6)])
    }

    fn with_memory(level: MemoryAdmission, body: impl FnOnce()) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(None));
            }
        }
        let _reset = Reset;
        MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(Some(level)));
        body();
    }

    #[test]
    fn a_small_request_uses_idle_units_that_no_earlier_waiter_needs() {
        with_memory(MemoryAdmission::Normal, || {
            let temp = tempfile::tempdir().unwrap();
            let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
            let holder = c.acquire(&six("holder", 4)).unwrap();
            contended(&mut c, &six("big", 4));
            contended(&mut c, &six("big-too", 4));

            granted(&mut c, &six("small", 2));
            release(&mut c, &holder);
            // The one that passed did not delay the first in line.
            let big = granted(&mut c, &six("big", 4));
            release(&mut c, &big);
            granted(&mut c, &six("big-too", 4));
        });
    }

    #[test]
    fn those_that_pass_a_waiter_always_leave_it_room() {
        with_memory(MemoryAdmission::Normal, || {
            let temp = tempfile::tempdir().unwrap();
            let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
            let holder = c.acquire(&six("holder", 3)).unwrap();
            contended(&mut c, &six("big", 4));

            let first = granted(&mut c, &six("first", 2));
            // One unit is idle, but with it the passers would hold three.
            contended(&mut c, &six("second", 1));
            // One that ended no longer counts.
            release(&mut c, &first);
            granted(&mut c, &six("second", 1));
            granted(&mut c, &six("third", 1));
            contended(&mut c, &six("fourth", 1));

            release(&mut c, &holder);
            granted(&mut c, &six("big", 4));
        });
    }

    #[test]
    fn a_waiter_keeps_its_room_beside_work_outside_the_queue() {
        with_memory(MemoryAdmission::Normal, || {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    UNQUEUED_OVERRIDE.with(|cell| cell.set(None));
                }
            }
            let _reset = Reset;
            let temp = tempfile::tempdir().unwrap();
            let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
            c.acquire(&six("holder", 3)).unwrap();
            contended(&mut c, &six("big", 4));
            UNQUEUED_OVERRIDE.with(|cell| cell.set(Some(1)));
            contended(&mut c, &six("two", 2));
            granted(&mut c, &six("one", 1));
        });
    }

    #[test]
    fn nobody_passes_a_waiter_while_memory_is_short() {
        with_memory(MemoryAdmission::Warning, || {
            let temp = tempfile::tempdir().unwrap();
            let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
            c.acquire(&six("holder", 4)).unwrap();
            contended(&mut c, &six("big", 4));
            contended(&mut c, &six("small", 2));
        });
    }

    #[test]
    fn dead_waiters_are_skipped_and_reaped() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let now = now_ms();
        let demands = r#"[{"kind":"capacity","value":"pool","units":4,"limit":4}]"#;
        for (request_id, pid, heartbeat_at) in [
            // The waiting process is gone.
            ("gone", reaped_pid(), now),
            // The PID answers (it is this test), but the waiter stopped polling.
            (
                "stale",
                i64::from(std::process::id()),
                now - WAITER_STALE_MS - 1,
            ),
        ] {
            c.conn
                .execute(
                    "INSERT INTO resource_waiters (request_id,request_digest,repository,run_id,\
                     waiter_pid,demands,reserved,enqueued_at,deadline_at,heartbeat_at) \
                     VALUES (?1,'digest','owner/repo','run',?2,?3,?3,?4,?5,?6)",
                    params![
                        request_id,
                        pid,
                        demands,
                        now - 1_000,
                        now + 600_000,
                        heartbeat_at
                    ],
                )
                .unwrap();
        }
        let next = capacity("next", 2);
        let explained = c.explain(&next).unwrap();
        assert!(explained.available, "dead waiters must not gate anyone");
        assert_eq!(explained.queue.unwrap().position, 0);
        assert_eq!(waiter_rows(&c).len(), 2, "explain is read-only");

        let attempt = c.acquire_attempt(&next, false, None, now_ms()).unwrap();
        assert!(attempt.result.is_ok());
        assert_eq!(attempt.reaped, 2);
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn timed_out_waiter_leaves_no_record() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        c.acquire(&key("holder", "shared")).unwrap();
        let error = c
            .acquire_with_wait(
                &key("waiter", "shared"),
                std::time::Duration::from_millis(300),
                |_| {},
            )
            .unwrap_err();
        assert!(matches!(error, HostResourceError::Conflict { .. }));
        assert!(waiter_rows(&c).is_empty());
        let stats = c.last_wait_stats().unwrap();
        assert!(stats.queued);
        assert_eq!(stats.position_at_enqueue, Some(0));
        assert!(stats.attempts >= 2, "{stats:?}");
        assert!(stats.final_queue.as_ref().unwrap().queued);
    }

    #[test]
    fn non_waiting_request_does_not_jump_the_queue() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let holder = c.acquire(&key("holder", "shared")).unwrap();
        let first = key("first", "shared");
        contended(&mut c, &first);
        release(&mut c, &holder);

        let reason = conflict_reason(c.acquire(&key("jumper", "shared")).unwrap_err());
        assert!(reason.contains("earlier waiting request"), "{reason}");
        // A key nobody waits for is unaffected.
        c.acquire(&key("unrelated", "other")).unwrap();
        granted(&mut c, &first);
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn queue_position_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let holder = c.acquire(&capacity("holder", 4)).unwrap();
        contended(&mut c, &capacity("first", 2));
        contended(&mut c, &capacity("second", 2));
        let third = capacity("third", 1);
        let queue = contended(&mut c, &third);
        assert_eq!(queue.position, 2);

        let explained = c.explain(&third).unwrap().queue.unwrap();
        assert!(explained.queued);
        assert_eq!(explained.position, 2);
        let standing = &explained.resources[0];
        assert_eq!(standing.resource, "pool");
        assert_eq!(standing.waiters_ahead, 2);
        assert_eq!(standing.waiters_behind, 0);
        assert_eq!(standing.units_ahead, 4);
        assert_eq!(standing.units_allocated, 4);
        assert_eq!(standing.holders[0].lease_id, holder.lease.lease_id);

        let fresh = c.explain(&capacity("fresh", 1)).unwrap().queue.unwrap();
        assert!(!fresh.queued);
        assert_eq!(fresh.position, 3, "a new request would join behind three");

        let positions = c
            .waiting()
            .unwrap()
            .into_iter()
            .map(|waiter| (waiter.request_id, waiter.position))
            .collect::<Vec<_>>();
        assert_eq!(
            positions,
            vec![
                ("first".to_string(), 0),
                ("second".to_string(), 1),
                ("third".to_string(), 2)
            ]
        );
    }

    #[test]
    fn old_style_acquire_against_migrated_store_still_works() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("h.db");
        // A store as the previous release leaves it: host store v2, no queue.
        {
            let previous = Connection::open(&db).unwrap();
            previous.execute_batch(SCHEMA).unwrap();
            previous.execute_batch(SUPERVISED_HOLD_MIGRATION).unwrap();
            previous
                .execute("UPDATE meta SET value=2 WHERE key='schema_version'", [])
                .unwrap();
        }
        let reader = HostResourceCoordinator::open_read_only(&db).unwrap();
        assert!(!waiters_table_exists(&reader.conn).unwrap());
        let explained = reader.explain(&capacity("reader", 1)).unwrap();
        assert!(explained.available);
        assert_eq!(explained.queue.unwrap().position, 0);
        drop(reader);

        let mut c = HostResourceCoordinator::open(&db).unwrap();
        assert!(waiters_table_exists(&c.conn).unwrap());
        assert_eq!(
            store_schema_version(&c.conn).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION,
            "the queue is additive; the store version is unchanged"
        );
        let holder = c.acquire(&capacity("holder", 4)).unwrap();
        contended(&mut c, &capacity("waiter", 2));
        release(&mut c, &holder);

        // An older binary's open and acquire: its schema statements, its
        // version check, and an insert that knows nothing about waiters.
        let mut old = Connection::open(&db).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        assert_eq!(
            validate_schema(&old).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION
        );
        let tx = old
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let generation: i64 = tx
            .query_row(
                "UPDATE meta SET value=value+1 WHERE key='generation' RETURNING value",
                [],
                |row| row.get(0),
            )
            .unwrap();
        tx.execute(
            "INSERT INTO resource_leases (lease_id,request_id,request_digest,repository,\
             worktree_fingerprint,run_id,generation,ownership_token,state,holder_pid,\
             created_at,expires_at,updated_at) \
             VALUES ('old-lease','old-request','old-digest','owner/repo','fingerprint',\
                     'old-run',?1,'old-token','active',?2,?3,?4,?3)",
            params![
                generation,
                i64::from(std::process::id()),
                now_ms(),
                now_ms() + 60_000
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO resource_allocations VALUES ('old-lease','slot','capacity','pool',2,4)",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
        drop(old);

        // The older binary took two units ahead of the queue (it cannot see
        // it), but the queue itself is intact and still ordered.
        assert_eq!(waiter_rows(&c), vec!["waiter".to_string()]);
        let queue = c.explain(&capacity("waiter", 2)).unwrap().queue.unwrap();
        assert!(queue.queued);
        assert_eq!(queue.resources[0].units_allocated, 2);
        granted(&mut c, &capacity("waiter", 2));
        assert!(waiter_rows(&c).is_empty());
    }

    fn pool(key: &str, units: u32, limit: u32) -> HostResourceRequirement {
        HostResourceRequirement {
            key: key.into(),
            resource: HostResourceKind::Capacity {
                pool: "pool".into(),
                units,
                limit,
                pressure: None,
            },
        }
    }

    fn bundle(id: &str, resources: Vec<HostResourceRequirement>) -> HostResourceRequest {
        let mut request = capacity(id, 1);
        request.resources = resources;
        request
    }

    fn reserved_of(coordinator: &HostResourceCoordinator, request_id: &str) -> Vec<String> {
        load_waiters(&coordinator.conn)
            .unwrap()
            .into_iter()
            .find(|waiter| waiter.request_id == request_id)
            .unwrap()
            .reserved()
            .iter()
            .map(|demand| format!("{}:{}", demand.kind, demand.value))
            .collect()
    }

    #[test]
    fn a_waiter_blocked_on_a_port_reserves_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let listener =
            std::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        c.acquire(&capacity("holder", 2)).unwrap();
        let waiter = bundle(
            "port-waiter",
            vec![
                pool("slot", 4, 4),
                HostResourceRequirement {
                    key: "port".into(),
                    resource: HostResourceKind::TcpPort {
                        start: port,
                        end: port,
                    },
                },
            ],
        );
        let queue = contended(&mut c, &waiter);
        assert!(queue.queued, "it keeps its place in line");
        assert!(reserved_of(&c, "port-waiter").is_empty());
        // The two free units are not held for a request that cannot run.
        c.acquire(&capacity("later", 2)).unwrap();
        drop(listener);
    }

    #[test]
    fn a_waiter_reserves_only_what_was_contended_for_it() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let key_holder = c.acquire(&key("key-holder", "shared")).unwrap();
        let waiter = bundle(
            "bundle",
            vec![
                pool("slot", 2, 4),
                HostResourceRequirement {
                    key: "lock".into(),
                    resource: HostResourceKind::ExclusiveKey {
                        name: "shared".into(),
                    },
                },
            ],
        );
        contended(&mut c, &waiter);
        assert_eq!(reserved_of(&c, "bundle"), vec!["exclusive_key:shared"]);
        // The pool was free for the waiter, so it is not held against others.
        let whole = c.acquire(&capacity("whole", 4)).unwrap();

        release(&mut c, &key_holder);
        // The key it waited for is free but still its turn.
        let reason = conflict_reason(c.acquire(&key("jumper", "shared")).unwrap_err());
        assert!(reason.contains("earlier waiting request"), "{reason}");
        // Now the pool blocks it: the pool joins its (sticky) reservation.
        contended(&mut c, &waiter);
        assert_eq!(
            reserved_of(&c, "bundle"),
            vec!["capacity:pool", "exclusive_key:shared"]
        );
        release(&mut c, &whole);
        let reason = conflict_reason(c.acquire(&capacity("three", 3)).unwrap_err());
        assert!(reason.contains("reserved for 1 earlier"), "{reason}");
        c.acquire(&capacity("one", 1)).unwrap();
        granted(&mut c, &waiter);
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn a_larger_declared_limit_cannot_overbook_an_earlier_reservation() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let holder = c.acquire(&capacity("holder", 4)).unwrap();
        let first = capacity("first", 4);
        contended(&mut c, &first);
        release(&mut c, &holder);

        let larger = bundle("larger", vec![pool("slot", 2, 8)]);
        let reason = conflict_reason(c.acquire(&larger).unwrap_err());
        assert!(reason.contains("reserved for 1 earlier"), "{reason}");
        granted(&mut c, &first);
        // Against the live holder the different limit is a policy refusal,
        // which waiting cannot resolve, so it leaves no waiter row.
        let attempt = c
            .acquire_attempt(&larger, false, Some(&registration()), now_ms())
            .unwrap();
        let Err(conflict) = attempt.result else {
            panic!("a mismatched limit must be refused");
        };
        assert_eq!(conflict.code, "capacity_policy_mismatch");
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn a_wait_longer_than_the_stale_threshold_keeps_its_place() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let mut holder = capacity("holder", 4);
        holder.ttl_seconds = 3_600;
        c.acquire(&holder).unwrap();
        let base = now_ms();
        let registration = WaitRegistration {
            pid: i64::from(std::process::id()),
            deadline_at: base + 36_000_000,
            ticket: None,
            enqueued_at: None,
        };
        let first = capacity("first", 2);
        let attempt = c
            .acquire_attempt(&first, false, Some(&registration), base)
            .unwrap();
        let ticket = attempt.ticket.unwrap();
        // Keep polling for well over the stale threshold.
        for step in 1..=5 {
            let now = base + step * (WAITER_STALE_MS / 2);
            let attempt = c
                .acquire_attempt(&first, false, Some(&registration), now)
                .unwrap();
            assert!(attempt.result.is_err());
            assert_eq!(attempt.reaped, 0, "the waiter's own row must stay live");
            assert_eq!(attempt.ticket, Some(ticket), "it must keep its place");
        }
        let later = capacity("later", 2);
        let attempt = c
            .acquire_attempt(
                &later,
                false,
                Some(&registration),
                base + 3 * WAITER_STALE_MS,
            )
            .unwrap();
        assert_eq!(attempt.queue.position, 1);
    }

    #[test]
    fn busy_writer_retries_only_within_the_original_wait_budget() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("h.db");
        let mut c = HostResourceCoordinator::open(&path).unwrap();
        c.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let request = key("waiter", "shared");
        let no_wait = c.acquire_with_wait(&request, std::time::Duration::ZERO, |_| unreachable!());
        assert!(matches!(no_wait, Err(HostResourceError::Sqlite(_))));
        assert_eq!(c.last_wait_stats().unwrap().attempts, 1);

        // A suspended process must not retry a busy transaction past its deadline.
        let base = now_ms();
        let mut ticks = [base, base, base + 2000].into_iter();
        let expired = c.acquire_with_wait_clocked(
            &request,
            std::time::Duration::from_secs(1),
            false,
            |_, _| unreachable!(),
            &mut || ticks.next().unwrap_or(base + 2000),
        );
        assert!(matches!(expired, Err(HostResourceError::Sqlite(_))));
        assert_eq!(c.last_wait_stats().unwrap().attempts, 1);

        // Release on the post-attempt clock read so the first acquisition
        // deterministically sees SQLITE_BUSY without relying on thread timing.
        let mut reads = 0;
        let granted = c
            .acquire_with_wait_clocked(
                &request,
                std::time::Duration::from_secs(5),
                false,
                |_, _| unreachable!(),
                &mut || {
                    reads += 1;
                    if reads == 3 {
                        writer.execute_batch("ROLLBACK").unwrap();
                    }
                    if reads > 5 { base + 6000 } else { base }
                },
            )
            .unwrap();
        assert_eq!(c.last_wait_stats().unwrap().attempts, 2);
        assert_eq!(c.list(false).unwrap().len(), 1);
        assert!(waiter_rows(&c).is_empty());
        release(&mut c, &granted);
    }

    #[test]
    fn a_wait_whose_wall_clock_deadline_passed_ends_without_a_dead_row() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        c.acquire(&key("holder", "shared")).unwrap();
        let base = now_ms();
        let calls = std::cell::Cell::new(0_u32);
        // The process "sleeps" for an hour right after its first attempt.
        let mut clock = || {
            let call = calls.get();
            calls.set(call + 1);
            if call < 2 { base } else { base + 3_600_000 }
        };
        let started = std::time::Instant::now();
        let error = c
            .acquire_with_wait_clocked(
                &key("sleeper", "shared"),
                std::time::Duration::from_secs(60),
                false,
                |_, _| Ok(()),
                &mut clock,
            )
            .unwrap_err();
        assert!(matches!(error, HostResourceError::Conflict { .. }));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(c.last_wait_stats().unwrap().attempts, 1);
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn failing_a_wait_heartbeat_withdraws_the_ticket() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        c.acquire(&capacity("holder", 4)).unwrap();
        let error = c
            .acquire_with_wait_checked(
                &capacity("waiting", 2),
                std::time::Duration::from_secs(30),
                |_| Err(HostResourceError::OwnershipMismatch("cache".into())),
            )
            .unwrap_err();
        assert!(matches!(error, HostResourceError::OwnershipMismatch(_)));
        assert_eq!(c.last_wait_stats().unwrap().attempts, 1);
        assert!(waiter_rows(&c).is_empty());
    }

    #[test]
    fn re_entry_keeps_the_original_ticket() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        c.acquire(&capacity("holder", 4)).unwrap();
        let first = capacity("first", 2);
        let ticket = c
            .acquire_attempt(&first, false, Some(&registration()), now_ms())
            .unwrap()
            .ticket
            .unwrap();
        contended(&mut c, &capacity("second", 2));
        // The first waiter's row is lost (as if reaped while it stalled).
        delete_waiter(&c.conn, "first", None).unwrap();
        let mut again = registration();
        again.ticket = Some(ticket);
        let attempt = c
            .acquire_attempt(&first, false, Some(&again), now_ms())
            .unwrap();
        assert_eq!(attempt.ticket, Some(ticket));
        assert_eq!(attempt.queue.position, 0);
        assert_eq!(
            waiter_rows(&c),
            vec!["first".to_string(), "second".to_string()]
        );
    }

    fn wait_for_waiters(coordinator: &HostResourceCoordinator, count: usize) {
        for _ in 0..400 {
            if coordinator.waiting().unwrap().len() >= count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{count} waiter(s) never queued");
    }

    #[test]
    fn two_connections_are_served_in_arrival_order() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("h.db");
        let mut main = HostResourceCoordinator::open(&db).unwrap();
        let holder = main.acquire(&capacity("holder", 4)).unwrap();
        let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let spawn = |id: &'static str, units: u32| {
            let db = db.clone();
            let order = order.clone();
            std::thread::spawn(move || {
                let mut c = HostResourceCoordinator::open(&db).unwrap();
                let grant = c
                    .acquire_with_wait(
                        &capacity(id, units),
                        std::time::Duration::from_secs(60),
                        |_| {},
                    )
                    .unwrap();
                order.lock().unwrap().push(id);
                std::thread::sleep(std::time::Duration::from_millis(300));
                release(&mut c, &grant);
            })
        };
        let big = spawn("big", 4);
        wait_for_waiters(&main, 1);
        let small = spawn("small", 2);
        wait_for_waiters(&main, 2);
        release(&mut main, &holder);
        big.join().unwrap();
        small.join().unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["big", "small"]);
        assert!(waiter_rows(&main).is_empty());
    }
}

//! Per-user, host-scoped coordination for scarce validation resources.
//!
//! This is intentionally separate from repository path leases: it must
//! coordinate independent clones, and it must never imply source ownership.

pub(crate) use managed_storage_inventory::{ManagedStorageOwner, ManagedStorageRootSetBinding};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
pub(crate) use wait_queue::describe_queue;
pub use wait_queue::{
    HostResourceQueueHolder, HostResourceQueueReport, HostResourceQueueStanding,
    HostResourceWaitStats, HostResourceWaiter, HostResourceWaiterDemand,
};

mod acquire;
mod acquire_wait;
mod advice;
mod allocation_rows;
mod allocations;
#[cfg(all(test, unix))]
mod attribution_tests;
mod available_memory;
mod busy;
pub(crate) mod cache_gc_fs;
mod child_exit;
mod child_quarantine;
mod child_stop;
mod child_wait;
mod conflicts;
mod database_identity;
mod dead_holders;
mod exit_codes;
mod explain;
mod inventory;
mod lease_types;
pub(crate) mod managed_storage_inventory;
mod managed_storage_schema;
mod memory_admission;
mod occupancy;
mod open;
mod open_read_only;
mod open_schema;
mod ownership;
mod plan;
mod ports;
mod producer_fence;
mod producer_fence_template;
mod reclaim;
mod reclaimable;
mod reconcile;
mod recover_request;
mod release;
mod report_types;
mod request_types;
mod request_validation;
mod run;
mod run_supervised;
mod schema;
mod schema_activation;
mod schema_migration;
mod schema_support;
mod schema_validation;
mod signals;
mod storage_capacity;
mod storage_digests;
mod storage_lineage;
mod storage_load;
mod storage_owners;
mod storage_policy;
mod storage_release;
mod storage_reserve;
mod storage_reserve_entry;
mod storage_settle;
mod storage_types;
mod storage_validation;
mod store_preflight;
mod supervise;
mod unqueued;
mod wait_queue;
mod waiter;

use advice::aggregate_conflict_code;
use advice::sanitize;
use advice::wait_advice;
use allocation_rows::allocation;
use allocation_rows::conflict;
use allocation_rows::host_resource_holder;
use allocation_rows::leases_for_conflict;
use allocations::plan_allocations;
use available_memory::host_memory_admission;
use child_exit::ProcessGroupObservation;
use child_exit::ResourceChild;
use child_exit::SupervisedProcessCompletion;
use child_exit::process_completion;
use child_quarantine::quarantine_unconfirmed_termination;
use child_stop::quarantine_run_lease_observed;
#[cfg(unix)]
#[cfg(test)]
use child_stop::signal_unreaped_process_group;
use child_stop::terminate_after_authority_loss;
use child_wait::AUTHORITY_LOSS_KILL_GRACE;
use child_wait::AUTHORITY_LOSS_TERM_GRACE;
use child_wait::wait_for_child_exit;
use conflicts::append_queue_conflicts;
use conflicts::mark_orphaned_holder_conflicts;
use conflicts::quarantine_conflicting_orphaned_holders;
use database_identity::HostResourceDatabaseIdentity;
use dead_holders::holder_process_is_gone;
use dead_holders::quarantine_dead_holders;
use dead_holders::quarantine_expired;
#[cfg(unix)]
use exit_codes::exit_signal;
#[cfg(not(unix))]
use exit_codes::exit_signal;
use exit_codes::portable_exit_code;
pub use lease_types::HostLeaseState;
pub use lease_types::HostResourceAllocation;
pub use lease_types::HostResourceGrant;
pub use lease_types::HostResourceLease;
use managed_storage_schema::MANAGED_STORAGE_ADOPTION_SCHEMA;
use managed_storage_schema::MANAGED_STORAGE_GROUP_SCHEMA;
use managed_storage_schema::MANAGED_STORAGE_PREPARATION_SETTLEMENT_PROOF_SCHEMA;
use managed_storage_schema::MANAGED_STORAGE_PREPARATION_SETTLEMENT_TRIGGER_DROP;
use managed_storage_schema::MANAGED_STORAGE_PRODUCER_SCHEMA;
pub use memory_admission::CapacityPressure;
#[cfg(test)]
pub(crate) use memory_admission::MEMORY_ADMISSION_OVERRIDE;
pub(crate) use memory_admission::MemoryAdmission;
pub(crate) use memory_admission::memory_admission_for;
pub(crate) use memory_admission::pressure_adjusted_limit;
use occupancy::Occupied;
use occupancy::load_occupied;
use occupancy::supervised_request_digest;
use ownership::load_lease;
use ownership::now_ms;
use ownership::random_hex;
use ownership::verify_ownership;
use ports::any_port_bindable;
use ports::blocker_recovery;
use ports::parse_port_range;
use producer_fence::managed_storage_producer_fence_schema;
use producer_fence::managed_storage_unresolved_producer_predicate_sql;
use producer_fence_template::MANAGED_STORAGE_PRODUCER_FENCE_SCHEMA_TEMPLATE;
use reclaim::reclaim_dead_capacity_with_diagnostics;
use reclaimable::pending_reap_candidates;
use reclaimable::quarantine_reclaimable;
use reclaimable::quarantine_reclaimable_with_diagnostics;
pub use report_types::HostResourceBlocker;
pub use report_types::HostResourceConflict;
pub use report_types::HostResourceExplanation;
pub use report_types::HostResourceHolder;
pub use report_types::HostResourceNotReapedLease;
pub use report_types::HostResourceNotReapedReason;
pub use report_types::HostResourcePlan;
pub use report_types::HostResourceReapLease;
pub use report_types::HostResourceReapPreview;
pub use report_types::HostResourceReapReport;
pub use report_types::HostResourceReapReportWithDiagnostics;
pub use report_types::HostResourceRunError;
pub use report_types::HostResourceRunReport;
pub use report_types::HostResourceWaitAdvice;
pub use request_types::HostResourceKind;
pub use request_types::HostResourceRequest;
pub use request_types::HostResourceRequirement;
use request_validation::request_digest;
use request_validation::validate_request;
use request_validation::validate_ttl;
use schema::SCHEMA;
use schema::SUPERVISED_HOLD_MIGRATION;
pub(crate) use schema_activation::ManagedStorageSchemaActivationConfirmation;
use schema_migration::has_supervised_capacity_hold;
use schema_migration::migrate_managed_storage_schema;
use schema_migration::migrate_writable_schema;
use schema_migration::store_schema_version;
use schema_support::validate_managed_storage_schema;
use schema_support::validate_managed_storage_schema_supported;
pub use schema_validation::default_host_resource_db_path;
pub use schema_validation::resource_environment_key;
pub use schema_validation::validate_host_resource_requirements;
use schema_validation::validate_schema;
#[cfg(unix)]
use signals::BlockedSignals;
use storage_capacity::ensure_managed_storage_row_capacity;
use storage_capacity::managed_storage_sum;
use storage_capacity::sql_u64;
use storage_digests::conflict_display;
use storage_digests::managed_storage_claim_digest;
use storage_digests::managed_storage_i64;
use storage_digests::managed_storage_policy_digest;
use storage_load::load_managed_storage_claim;
use storage_load::load_managed_storage_lineage;
use storage_load::load_managed_storage_policy;
use storage_load::managed_storage_refusal;
pub(crate) use storage_types::ManagedStorageClaim;
pub(crate) use storage_types::ManagedStorageClaimRequest;
pub(crate) use storage_types::ManagedStorageClaimState;
use storage_types::ManagedStorageLineage;
use storage_types::ManagedStorageMutationBaseline;
pub(crate) use storage_types::ManagedStoragePolicy;
pub(crate) use storage_types::ManagedStorageReservationResult;
pub(crate) use storage_types::VerifiedManagedStorageRemoval;
use storage_validation::validate_managed_storage_claim_request;
use storage_validation::validate_managed_storage_identifier;
use storage_validation::validate_managed_storage_policy;
use store_preflight::preflight_existing_store_versions;
use store_preflight::preflight_existing_store_versions_through;
use store_preflight::preflight_managed_storage_schema_through;
use supervise::spawn_resource_process;
use supervise::supervise_process;
#[cfg(test)]
pub(crate) use unqueued::UNQUEUED_OVERRIDE;
#[cfg(test)]
pub(crate) use unqueued::published_units;
pub(crate) use unqueued::{HOST_BUILD_POOL, publish_unqueued};
use unqueued::{admitted_units, unqueued_units};

pub const HOST_RESOURCE_SCHEMA_VERSION: u32 = 1;

/// Additive ledger version, independent of the host-resource store version.
pub(crate) const MANAGED_STORAGE_SCHEMA_VERSION: u32 = 4;

pub const HOST_RESOURCE_REQUEST_SCHEMA_VERSION: u32 = 1;

const HOST_RESOURCE_STORE_SCHEMA_VERSION: u32 = 2;

const MIN_TTL_SECONDS: u64 = 15;

const MAX_TTL_SECONDS: u64 = 86_400;

/// Bound each repository's durable managed-storage ledger, including policy
/// rows and released claim tombstones retained for idempotency. This is a
/// per-repository bound; it does not constrain unrelated repositories sharing
/// the host resource database.
const MAX_MANAGED_STORAGE_ROWS_PER_REPOSITORY: i64 = 16_384;

const ORPHANED_HOLDER_CONFLICT_CODE: &str = "orphaned_holder";

/// Bounded queue wait for short in-product acquisitions that never waited
/// before the queue existed. A live waiter can now reserve a free pool or key
/// for its turn; this lets such a caller take its own turn when the earlier
/// waiter is granted and done shortly, instead of failing outright.
pub(crate) const BRIEF_ACQUIRE_QUEUE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum HostResourceError {
    #[error(
        "host resource state at {}",
        crate::host_state::describe_host_state_io(path, source)
    )]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("host resource database: {}", crate::host_state::describe_host_state_sqlite(.0))]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid host resource request: {0}")]
    InvalidRequest(String),
    #[error("request {0:?} was already used with different contents")]
    IdempotencyMismatch(String),
    #[error("request {request_id:?} is {state}; use a new request id")]
    RequestNotActive { request_id: String, state: String },
    #[error("{}", conflict_display(.code, .message, .conflicts))]
    Conflict {
        code: String,
        message: String,
        conflicts: Vec<HostResourceConflict>,
    },
    #[error("no host resource lease {0:?}")]
    LeaseNotFound(String),
    #[error("ownership credentials do not match host resource lease {0:?}")]
    OwnershipMismatch(String),
    #[error("lease {lease_id:?} generation is {actual}, not {confirmed}")]
    GenerationMismatch {
        lease_id: String,
        confirmed: u64,
        actual: u64,
    },
    #[error("lease {lease_id:?} is {state}, not quarantined")]
    NotQuarantined { lease_id: String, state: String },
    #[error("cannot find per-user state directory; set AETHYME_HOST_STATE_DIR")]
    StateDirectoryUnavailable,
}

pub struct HostResourceCoordinator {
    conn: Connection,
    path: PathBuf,
    database_identity: Option<HostResourceDatabaseIdentity>,
    /// Evidence from the most recent `acquire_with_wait` or `run`
    /// acquisition on this coordinator, for command metrics and contention
    /// output.
    last_wait: Option<HostResourceWaitStats>,
}

/// One acquisition transaction's outcome. Contention is a value here, not an
/// error, so the waiting loop can read the queue standing it computed.
struct AcquireAttempt {
    result: Result<HostResourceGrant, AttemptConflict>,
    /// This request's waiter ticket after the attempt, when it has a row.
    ticket: Option<i64>,
    reaped: u64,
    times_skipped: u64,
    queue: HostResourceQueueReport,
}

struct AttemptConflict {
    code: String,
    message: String,
    conflicts: Vec<HostResourceConflict>,
}

impl From<AttemptConflict> for HostResourceError {
    fn from(conflict: AttemptConflict) -> Self {
        HostResourceError::Conflict {
            code: conflict.code,
            message: conflict.message,
            conflicts: conflict.conflicts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_request_is_named_by_what_it_asked_for() {
        let storage =
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
                .to_string();
        assert_eq!(
            storage,
            "managed storage unavailable (host resource, not a path lease): claim does not exist"
        );
        let ports = HostResourceError::from(AttemptConflict {
            code: "resource_contention".into(),
            message: "no broker-free and OS-bindable port remains".into(),
            conflicts: vec![conflict(
                "resource_contention",
                "http",
                "tcp_port",
                "4000-4001".into(),
                "no broker-free and OS-bindable port remains",
                None,
            )],
        })
        .to_string();
        assert!(ports.starts_with("port unavailable"), "{ports}");
        assert!(!ports.contains("waiting is normal"), "{ports}");
        let slot = HostResourceError::from(AttemptConflict {
            code: "resource_contention".into(),
            message: "pool has 6/6 units in use".into(),
            conflicts: vec![conflict(
                "resource_contention",
                "build",
                "capacity",
                "aethyme-host-build:3/6".into(),
                "pool has 6/6 units in use",
                None,
            )],
        })
        .to_string();
        assert!(slot.starts_with("build/cache slot busy"), "{slot}");
        assert!(slot.contains("waiting is normal"), "{slot}");
    }

    fn managed_policy(
        repository: &str,
        filesystem_id: &str,
        cap: u64,
        reserve: u64,
    ) -> ManagedStoragePolicy {
        ManagedStoragePolicy {
            repository: repository.into(),
            filesystem_id: filesystem_id.into(),
            managed_cap_bytes: cap,
            free_reserve_bytes: reserve,
        }
    }

    fn managed_claim(claim_id: &str, bytes: u64) -> ManagedStorageClaimRequest {
        ManagedStorageClaimRequest {
            repository: "aethyme-main".into(),
            filesystem_id: "device-42".into(),
            claim_id: claim_id.into(),
            materialization: "session-worktree".into(),
            root_identity: format!("root:{claim_id}"),
            reserved_bytes: bytes,
        }
    }

    fn conflict_code(error: HostResourceError) -> String {
        match error {
            HostResourceError::Conflict { code, .. } => code,
            other => panic!("expected managed-storage refusal, got {other:?}"),
        }
    }

    fn newly_reserved(result: ManagedStorageReservationResult) -> ManagedStorageClaim {
        match result {
            ManagedStorageReservationResult::Created(claim) => claim,
            ManagedStorageReservationResult::Existing(claim) => {
                panic!("existing claim did not grant a new materialization: {claim:?}")
            }
        }
    }

    fn existing_claim(result: ManagedStorageReservationResult) -> ManagedStorageClaim {
        match result {
            ManagedStorageReservationResult::Existing(claim) => claim,
            ManagedStorageReservationResult::Created(claim) => {
                panic!("claim unexpectedly granted a new materialization: {claim:?}")
            }
        }
    }

    fn migration_snapshot_tables(version: i64) -> Vec<&'static str> {
        let mut tables = vec![
            "managed_storage_policies",
            "managed_storage_claims",
            "managed_storage_claim_lineage",
        ];
        if version >= 2 {
            tables.extend([
                "managed_storage_claim_groups",
                "managed_storage_claim_group_members",
            ]);
        }
        if version >= 3 {
            tables.extend([
                "managed_storage_preparation_producers",
                "managed_storage_preparation_steps",
            ]);
        }
        tables
    }

    fn table_rows(conn: &Connection, table: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut statement = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let column_count = statement.column_count();
        statement
            .query_map([], |row| {
                (0..column_count)
                    .map(|column| row.get(column))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    fn migration_snapshot(
        conn: &Connection,
        version: i64,
    ) -> Vec<(String, Vec<Vec<rusqlite::types::Value>>)> {
        migration_snapshot_tables(version)
            .into_iter()
            .map(|table| (table.to_owned(), table_rows(conn, table)))
            .collect()
    }

    fn seed_migration_legacy_rows(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO managed_storage_policies
                (repository,filesystem_id,managed_cap_bytes,free_reserve_bytes,policy_digest,updated_at)
             VALUES ('migration-repo','migration-fs',16384,512,'policy-v1',101);
             INSERT INTO managed_storage_claims
                (repository,filesystem_id,claim_id,request_digest,policy_digest,
                 policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
                 state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
                 created_at,updated_at)
             VALUES ('migration-repo','migration-fs','legacy-claim','request-v1','policy-v1',
                     16384,512,'session-worktree','root-v1','charged',4096,0,3000,NULL,102,103);
             INSERT INTO managed_storage_claim_lineage
                (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                 root_instance_id,superseded_by_claim_id,updated_at)
             VALUES ('migration-repo','migration-fs','legacy-claim',NULL,3000,
                     'legacy-root-instance',NULL,104);",
        )
        .unwrap();
    }

    fn seed_v3_managed_rows(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO managed_storage_claim_groups
                (repository,group_id,request_id,lease_id,generation,materialization,
                 root_set_digest,pre_inventory_digest,member_manifest_digest,manifest_digest,
                 member_count,state,receipt_digest,created_at,updated_at)
             VALUES ('migration-repo','legacy-group','legacy-request','legacy-lease',7,
                     'session-worktree',printf('%064d',1),printf('%064d',2),
                     printf('%064d',3),printf('%064d',4),1,'reserved',NULL,201,202);
             INSERT INTO managed_storage_claim_group_members
                (repository,group_id,ordinal,filesystem_id,claim_id,root_identity,
                 claim_request_digest,requested_bytes,reserved_bytes,predecessor_claim_id,
                 baseline_bytes,root_instance_id)
             VALUES ('migration-repo','legacy-group',0,'migration-fs','legacy-claim',
                     'root-v1',printf('%064d',5),4096,2048,NULL,3000,
                     'legacy-root-instance');
             INSERT INTO managed_storage_preparation_producers
                (repository,producer_id,group_id,request_id,lease_id,generation,
                 materialization,root_set_digest,pre_inventory_digest,member_manifest_digest,
                 manifest_digest,plan_digest,step_count,next_step_ordinal,state,created_at,updated_at)
             VALUES ('migration-repo',printf('%064d',6),'legacy-group','legacy-request',
                     'legacy-lease',7,'session-worktree',printf('%064d',1),
                     printf('%064d',2),printf('%064d',3),printf('%064d',4),
                     printf('%064d',7),1,0,'active',203,204);
             INSERT INTO managed_storage_preparation_steps
                (repository,producer_id,ordinal,name,step_digest,state,intent_token,
                 outcome_code,exit_code,terminal_digest,created_at,updated_at)
             VALUES ('migration-repo',printf('%064d',6),0,'legacy-step',
                     printf('%064d',8),'planned',NULL,NULL,NULL,NULL,205,206);",
        )
        .unwrap();
    }

    fn seed_v3_root_mutation_rows(conn: &Connection, settled_without_proof: bool) {
        conn.execute_batch(
            "INSERT INTO managed_storage_claims
                (repository,filesystem_id,claim_id,request_digest,policy_digest,
                 policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
                 state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
                 created_at,updated_at)
             VALUES ('migration-repo','migration-fs','legacy-next','request-next','policy-v1',
                     16384,512,'session-worktree','root-v1','reserved',1024,1024,NULL,NULL,210,211);
             INSERT INTO managed_storage_claim_groups
                (repository,group_id,request_id,lease_id,generation,materialization,
                 root_set_digest,pre_inventory_digest,member_manifest_digest,manifest_digest,
                 member_count,state,receipt_digest,created_at,updated_at)
             VALUES ('migration-repo','successor-group','successor-request','successor-lease',8,
                     'session-worktree',printf('%064d',11),printf('%064d',12),
                     printf('%064d',13),printf('%064d',14),1,'reserved',NULL,212,213);
             INSERT INTO resource_leases
                (lease_id,request_id,request_digest,repository,worktree_fingerprint,run_id,
                 generation,ownership_token,state,holder_pid,created_at,expires_at,updated_at,released_at)
             VALUES ('legacy-lease','legacy-request','legacy-digest','migration-repo',
                     'legacy-worktree','legacy-run',7,'legacy-token','active',123,200,400,201,NULL);",
        )
        .unwrap();
        if settled_without_proof {
            conn.execute_batch(
                "DROP TRIGGER managed_storage_preparation_group_update_fence;
                 UPDATE managed_storage_preparation_steps
                    SET state='terminal',intent_token=printf('%064d',15),
                        outcome_code='succeeded',exit_code=0,
                        terminal_digest=printf('%064d',16),updated_at=214
                  WHERE repository='migration-repo' AND producer_id=printf('%064d',6) AND ordinal=0;
                 UPDATE managed_storage_preparation_producers
                    SET state='steps_complete',next_step_ordinal=1,updated_at=215
                  WHERE repository='migration-repo' AND producer_id=printf('%064d',6);
                 UPDATE managed_storage_claim_groups
                    SET state='settled',receipt_digest=printf('%064d',17),updated_at=216
                  WHERE repository='migration-repo' AND group_id='legacy-group';",
            )
            .unwrap();
        }
    }

    fn seed_valid_settled_producer(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO managed_storage_claims
                (repository,filesystem_id,claim_id,request_digest,policy_digest,
                 policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
                 state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
                 created_at,updated_at)
             VALUES ('proof-repo','proof-fs','proof-claim','request-proof','policy-proof',
                     16384,512,'session-worktree','root-proof','charged',4096,0,3000,NULL,301,302);
             INSERT INTO managed_storage_claim_lineage
                (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                 root_instance_id,superseded_by_claim_id,updated_at)
             VALUES ('proof-repo','proof-fs','proof-claim',NULL,3000,
                     'root-instance-proof',NULL,303);
             INSERT INTO managed_storage_claim_groups
                (repository,group_id,request_id,lease_id,generation,materialization,
                 root_set_digest,pre_inventory_digest,member_manifest_digest,manifest_digest,
                 member_count,state,receipt_digest,created_at,updated_at)
             VALUES ('proof-repo','proof-group','proof-request','proof-lease',12,
                     'session-worktree',printf('%064d',21),printf('%064d',22),
                     printf('%064d',23),printf('%064d',24),1,'reserved',NULL,304,305);
             INSERT INTO managed_storage_claim_group_members
                (repository,group_id,ordinal,filesystem_id,claim_id,root_identity,
                 claim_request_digest,requested_bytes,reserved_bytes,predecessor_claim_id,
                 baseline_bytes,root_instance_id)
             VALUES ('proof-repo','proof-group',0,'proof-fs','proof-claim','root-proof',
                     printf('%064d',25),4096,2048,NULL,3000,'root-instance-proof');
             INSERT INTO managed_storage_preparation_producers
                (repository,producer_id,group_id,request_id,lease_id,generation,
                 materialization,root_set_digest,pre_inventory_digest,member_manifest_digest,
                 manifest_digest,plan_digest,step_count,next_step_ordinal,state,created_at,updated_at)
             VALUES ('proof-repo',printf('%064d',26),'proof-group','proof-request',
                     'proof-lease',12,'session-worktree',printf('%064d',21),
                     printf('%064d',22),printf('%064d',23),printf('%064d',24),
                     printf('%064d',27),1,0,'active',306,307);
             INSERT INTO managed_storage_preparation_steps
                (repository,producer_id,ordinal,name,step_digest,state,intent_token,
                 outcome_code,exit_code,terminal_digest,created_at,updated_at)
             VALUES ('proof-repo',printf('%064d',26),0,'proof-step',printf('%064d',28),
                     'planned',NULL,NULL,NULL,NULL,308,309);
             UPDATE managed_storage_preparation_producers
                SET state='intent',updated_at=310
              WHERE repository='proof-repo' AND producer_id=printf('%064d',26);
             UPDATE managed_storage_preparation_steps
                SET state='intent',intent_token=printf('%064d',29),updated_at=311
              WHERE repository='proof-repo' AND producer_id=printf('%064d',26) AND ordinal=0;
             UPDATE managed_storage_preparation_steps
                SET state='terminal',outcome_code='succeeded',exit_code=0,
                    terminal_digest=printf('%064d',30),updated_at=312
              WHERE repository='proof-repo' AND producer_id=printf('%064d',26) AND ordinal=0;
             UPDATE managed_storage_preparation_producers
                SET state='steps_complete',next_step_ordinal=1,updated_at=313
              WHERE repository='proof-repo' AND producer_id=printf('%064d',26);
             INSERT INTO managed_storage_preparation_settlement_proofs
                (repository,group_id,request_id,lease_id,generation,materialization,
                 root_set_digest,pre_inventory_digest,member_manifest_digest,manifest_digest,
                 producer_id,plan_digest,ordered_steps_digest,inventory_digest,
                 aggregate_digest,created_at)
             VALUES ('proof-repo','proof-group','proof-request','proof-lease',12,
                     'session-worktree',printf('%064d',21),printf('%064d',22),
                     printf('%064d',23),printf('%064d',24),printf('%064d',26),
                     printf('%064d',27),printf('%064d',31),printf('%064d',32),
                     printf('%064d',33),314);
             UPDATE managed_storage_claim_groups
                SET state='settled',receipt_digest=printf('%064d',33),updated_at=315
              WHERE repository='proof-repo' AND group_id='proof-group';",
        )
        .unwrap();
    }

    fn seed_old_v3_replaced_triggers(conn: &Connection) {
        for (name, event, table) in [
            (
                "managed_storage_preparation_claim_update_fence",
                "UPDATE",
                "managed_storage_claims",
            ),
            (
                "managed_storage_preparation_lineage_update_fence",
                "UPDATE",
                "managed_storage_claim_lineage",
            ),
            (
                "managed_storage_preparation_group_update_fence",
                "UPDATE",
                "managed_storage_claim_groups",
            ),
            (
                "managed_storage_preparation_lease_identity_fence",
                "UPDATE",
                "resource_leases",
            ),
            (
                "managed_storage_preparation_lease_state_fence",
                "UPDATE",
                "resource_leases",
            ),
            (
                "managed_storage_preparation_allocation_delete_fence",
                "DELETE",
                "resource_allocations",
            ),
            (
                "managed_storage_preparation_reaper_skip",
                "INSERT",
                "resource_reap_observations",
            ),
        ] {
            conn.execute_batch(&format!(
                "CREATE TRIGGER {name} BEFORE {event} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'old schema-v3 fence'); END;"
            ))
            .unwrap();
        }
    }

    fn create_managed_schema_fixture(
        path: &std::path::Path,
        managed_version: i64,
    ) -> Vec<(String, Vec<Vec<rusqlite::types::Value>>)> {
        assert!((1..=4).contains(&managed_version));
        let mut conn = Connection::open(path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(SUPERVISED_HOLD_MIGRATION).unwrap();
        conn.execute("UPDATE meta SET value=2 WHERE key='schema_version'", [])
            .unwrap();
        // The additive waiter queue is part of the current host store; its
        // one-time creation on an older store is covered in wait_queue tests.
        conn.execute_batch(wait_queue::RESOURCE_WAITER_SCHEMA)
            .unwrap();
        seed_migration_legacy_rows(&conn);

        if managed_version >= 2 {
            conn.execute_batch(MANAGED_STORAGE_GROUP_SCHEMA).unwrap();
            conn.execute(
                "UPDATE managed_storage_meta SET value=2 WHERE key='schema_version'",
                [],
            )
            .unwrap();
        }
        if managed_version >= 3 {
            conn.execute_batch(MANAGED_STORAGE_PRODUCER_SCHEMA).unwrap();
            seed_v3_managed_rows(&conn);
            seed_old_v3_replaced_triggers(&conn);
            conn.execute(
                "UPDATE managed_storage_meta SET value=3 WHERE key='schema_version'",
                [],
            )
            .unwrap();
        }
        if managed_version == 4 {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            migrate_managed_storage_schema(&tx).unwrap();
            tx.commit().unwrap();
        }

        let snapshot = migration_snapshot(&conn, managed_version);
        drop(conn);
        snapshot
    }

    fn directory_entries(path: &std::path::Path) -> Vec<String> {
        let mut entries = std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        entries.sort();
        entries
    }

    fn managed_schema_objects(conn: &Connection) -> Vec<(String, String, Option<String>)> {
        let mut statement = conn
            .prepare(
                "SELECT type,name,sql FROM sqlite_master
                 WHERE name GLOB 'managed_storage_*' ORDER BY type,name",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    fn managed_schema_row_counts(conn: &Connection) -> Vec<(String, i64)> {
        [
            "managed_storage_policies",
            "managed_storage_claims",
            "managed_storage_claim_lineage",
            "managed_storage_claim_groups",
            "managed_storage_claim_group_members",
            "managed_storage_preparation_producers",
            "managed_storage_preparation_steps",
            "managed_storage_preparation_settlement_proofs",
            "managed_storage_adoptions",
        ]
        .into_iter()
        .map(|table| {
            let count = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            (table.to_owned(), count)
        })
        .collect()
    }

    #[test]
    fn managed_storage_tables_are_additive_to_host_schema_v1() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let legacy = Connection::open(&db).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
             INSERT INTO meta VALUES ('schema_version', 1);",
            )
            .unwrap();
        drop(legacy);

        let coordinator = HostResourceCoordinator::open(&db).unwrap();
        let host_version: i64 = coordinator
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let ledger_version: i64 = coordinator
            .conn
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(host_version, i64::from(HOST_RESOURCE_STORE_SCHEMA_VERSION));
        assert_eq!(ledger_version, 1);
        preflight_managed_storage_schema_through(&coordinator.conn, 1).unwrap();
    }

    #[test]
    fn managed_storage_addition_preserves_existing_host_schema_v2() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let legacy = Connection::open(&db).unwrap();
        legacy
            .execute_batch(
                SCHEMA
                    .split("CREATE TABLE IF NOT EXISTS managed_storage_meta")
                    .next()
                    .unwrap(),
            )
            .unwrap();
        legacy.execute_batch(SUPERVISED_HOLD_MIGRATION).unwrap();
        legacy
            .execute("UPDATE meta SET value=2 WHERE key='schema_version'", [])
            .unwrap();
        drop(legacy);
        let coordinator = HostResourceCoordinator::open(&db).unwrap();
        assert_eq!(
            store_schema_version(&coordinator.conn).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION
        );
        validate_managed_storage_schema_supported(&coordinator.conn).unwrap();
        validate_schema(&coordinator.conn).unwrap();
        let managed_version: i64 = coordinator
            .conn
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(managed_version, 1);
    }

    fn assert_managed_schema_migrates_from(version: i64) {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let before = create_managed_schema_fixture(&db, version);
        let before_connection = Connection::open(&db).unwrap();
        let before_objects = managed_schema_objects(&before_connection);
        let before_schema_cookie: i64 = before_connection
            .query_row("PRAGMA schema_version", [], |row| row.get(0))
            .unwrap();
        drop(before_connection);

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        assert_eq!(managed_schema_objects(&coordinator.conn), before_objects);
        let opened_schema_cookie: i64 = coordinator
            .conn
            .query_row("PRAGMA schema_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(opened_schema_cookie, before_schema_cookie);
        assert_eq!(
            store_schema_version(&coordinator.conn).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION
        );
        assert_eq!(MANAGED_STORAGE_SCHEMA_VERSION, 4);
        let opened_version: i64 = coordinator
            .conn
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            opened_version, version,
            "ordinary open must preserve the managed floor"
        );
        assert_eq!(migration_snapshot(&coordinator.conn, version), before);
        let confirmation = ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
            &db,
            ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
        )
        .unwrap();
        coordinator
            .activate_managed_storage_schema(confirmation)
            .unwrap();
        validate_schema(&coordinator.conn).unwrap();
        validate_managed_storage_schema(&coordinator.conn).unwrap();
        assert_eq!(
            migration_snapshot(&coordinator.conn, version),
            before,
            "legacy rows must retain their SQLite values while explicitly migrating v{version} to v4"
        );
        if version == 3 {
            let old_guard_count: i64 = coordinator
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master
                     WHERE type='trigger' AND sql LIKE '%old schema-v3 fence%'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(old_guard_count, 0, "v3 fence triggers must be replaced");
        }
    }

    #[test]
    fn managed_storage_schema_v1_migrates_to_v4_preserving_legacy_rows() {
        assert_managed_schema_migrates_from(1);
    }

    #[test]
    fn managed_storage_schema_v2_migrates_to_v4_preserving_legacy_rows() {
        assert_managed_schema_migrates_from(2);
    }

    #[test]
    fn managed_storage_schema_v3_migrates_to_v4_preserving_legacy_rows() {
        assert_managed_schema_migrates_from(3);
    }

    #[test]
    fn managed_storage_schema_v4_open_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let expected_legacy = create_managed_schema_fixture(&db, 4);

        let first = HostResourceCoordinator::open(&db).unwrap();
        let first_objects = managed_schema_objects(&first.conn);
        let first_counts = managed_schema_row_counts(&first.conn);
        let first_schema_cookie: i64 = first
            .conn
            .query_row("PRAGMA schema_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            store_schema_version(&first.conn).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION
        );
        assert_eq!(migration_snapshot(&first.conn, 4), expected_legacy);
        drop(first);

        let second = HostResourceCoordinator::open(&db).unwrap();
        assert_eq!(
            store_schema_version(&second.conn).unwrap(),
            HOST_RESOURCE_STORE_SCHEMA_VERSION
        );
        validate_managed_storage_schema(&second.conn).unwrap();
        let second_schema_cookie: i64 = second
            .conn
            .query_row("PRAGMA schema_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(second_schema_cookie, first_schema_cookie);
        assert_eq!(managed_schema_objects(&second.conn), first_objects);
        assert_eq!(managed_schema_row_counts(&second.conn), first_counts);
        assert_eq!(migration_snapshot(&second.conn, 4), expected_legacy);
    }

    #[test]
    fn managed_storage_schema_activation_requires_exact_confirmation_and_same_database() {
        let temp = tempfile::tempdir().unwrap();
        let first_db = temp.path().join("first.db");
        let second_db = temp.path().join("second.db");
        create_managed_schema_fixture(&first_db, 1);
        create_managed_schema_fixture(&second_db, 1);
        let mut first = HostResourceCoordinator::open(&first_db).unwrap();
        let mut second = HostResourceCoordinator::open(&second_db).unwrap();

        assert!(
            ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
                &first_db,
                "not-an-activation-confirmation",
            )
            .is_err()
        );
        let first_confirmation = ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
            &first_db,
            ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
        )
        .unwrap();
        assert!(
            second
                .activate_managed_storage_schema(first_confirmation)
                .is_err()
        );
        for coordinator in [&first, &second] {
            let version: i64 = coordinator
                .conn
                .query_row(
                    "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(version, 1);
        }

        first
            .activate_managed_storage_schema(
                ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
                    &first_db,
                    ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
                )
                .unwrap(),
            )
            .unwrap();
        let activated_version: i64 = first
            .conn
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(activated_version, 4);
    }

    #[cfg(unix)]
    #[test]
    fn managed_storage_schema_activation_refuses_database_alias_replacement() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let opened_db = temp.path().join("opened.db");
        let replacement_db = temp.path().join("replacement.db");
        let alias = temp.path().join("host.db");
        create_managed_schema_fixture(&opened_db, 1);
        create_managed_schema_fixture(&replacement_db, 1);
        symlink(&opened_db, &alias).unwrap();

        let mut coordinator = HostResourceCoordinator::open(&alias).unwrap();
        let confirmation = ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
            &alias,
            ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
        )
        .unwrap();
        std::fs::remove_file(&alias).unwrap();
        symlink(&replacement_db, &alias).unwrap();

        assert!(
            coordinator
                .activate_managed_storage_schema(confirmation)
                .is_err()
        );
        for path in [&opened_db, &replacement_db] {
            let connection =
                Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let version: i64 = connection
                .query_row(
                    "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                version, 1,
                "replacement refusal must not migrate either file"
            );
        }
    }

    #[test]
    fn managed_storage_schema_activation_anchors_relative_path_at_open() {
        let current_dir = std::env::current_dir().unwrap();
        let temp = tempfile::Builder::new()
            .prefix("managed-schema-activation-")
            .tempdir_in(&current_dir)
            .unwrap();
        let relative_db = temp
            .path()
            .strip_prefix(&current_dir)
            .unwrap()
            .join("host.db");
        let absolute_db = current_dir.join(&relative_db);
        create_managed_schema_fixture(&absolute_db, 1);

        let mut coordinator = HostResourceCoordinator::open(&relative_db).unwrap();
        assert_eq!(
            coordinator
                .database_identity
                .as_ref()
                .unwrap()
                .requested_path,
            absolute_db
        );
        let confirmation = ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
            &relative_db,
            ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
        )
        .unwrap();
        coordinator
            .activate_managed_storage_schema(confirmation)
            .unwrap();
    }

    fn assert_v3_root_mutations_fenced(settled_without_proof: bool) {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("legacy-v3.db");
        create_managed_schema_fixture(&db, 3);
        let seed = Connection::open(&db).unwrap();
        seed_v3_root_mutation_rows(&seed, settled_without_proof);
        drop(seed);

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let opened_version: i64 = coordinator
            .conn
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(opened_version, 3, "ordinary open must retain legacy v3");
        coordinator
            .activate_managed_storage_schema(
                ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
                    &db,
                    ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
                )
                .unwrap(),
            )
            .unwrap();
        let proof_count: i64 = coordinator
            .conn
            .query_row(
                "SELECT COUNT(*) FROM managed_storage_preparation_settlement_proofs
                 WHERE repository='migration-repo' AND group_id='legacy-group'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(proof_count, 0, "migration must not fabricate a v4 proof");

        let insert_claim = coordinator.conn.execute(
            "INSERT INTO managed_storage_claims
                (repository,filesystem_id,claim_id,request_digest,policy_digest,
                 policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
                 state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
                 created_at,updated_at)
             VALUES ('migration-repo','migration-fs','future-claim','request-future','policy-v1',
                     16384,512,'session-worktree','root-v1','reserved',512,512,NULL,NULL,301,302)",
            [],
        );
        assert!(
            insert_claim.is_err(),
            "unresolved producer must block claim insertion"
        );

        let update_claim = coordinator.conn.execute(
            "UPDATE managed_storage_claims SET state='cleanup_pending',updated_at=303
             WHERE repository='migration-repo' AND filesystem_id='migration-fs'
               AND claim_id='legacy-claim'",
            [],
        );
        assert!(
            update_claim.is_err(),
            "unresolved producer must block claim update"
        );

        let insert_lineage = coordinator.conn.execute(
            "INSERT INTO managed_storage_claim_lineage
                (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                 root_instance_id,superseded_by_claim_id,updated_at)
             VALUES ('migration-repo','migration-fs','legacy-next','legacy-claim',3000,
                     'legacy-root-instance',NULL,304)",
            [],
        );
        assert!(
            insert_lineage.is_err(),
            "unresolved producer must block lineage insertion"
        );

        let update_lineage = coordinator.conn.execute(
            "UPDATE managed_storage_claim_lineage SET baseline_bytes=3001,updated_at=305
             WHERE repository='migration-repo' AND filesystem_id='migration-fs'
               AND claim_id='legacy-claim'",
            [],
        );
        assert!(
            update_lineage.is_err(),
            "unresolved producer must block lineage update"
        );

        let insert_member = coordinator.conn.execute(
            "INSERT INTO managed_storage_claim_group_members
                (repository,group_id,ordinal,filesystem_id,claim_id,root_identity,
                 claim_request_digest,requested_bytes,reserved_bytes,predecessor_claim_id,
                 baseline_bytes,root_instance_id)
             VALUES ('migration-repo','successor-group',0,'migration-fs','legacy-next','root-v1',
                     printf('%064d',18),1024,512,'legacy-claim',3000,'legacy-root-instance')",
            [],
        );
        assert!(
            insert_member.is_err(),
            "unresolved producer must block successor membership"
        );

        let release_lease = coordinator.conn.execute(
            "UPDATE resource_leases SET state='released',released_at=306,updated_at=306
             WHERE lease_id='legacy-lease' AND generation=7",
            [],
        );
        assert!(
            release_lease.is_err(),
            "unresolved producer must block lease release"
        );

        let claim_state: String = coordinator
            .conn
            .query_row(
                "SELECT state FROM managed_storage_claims
                 WHERE repository='migration-repo' AND filesystem_id='migration-fs'
                   AND claim_id='legacy-claim'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(claim_state, "charged");
        let lineage_baseline: i64 = coordinator
            .conn
            .query_row(
                "SELECT baseline_bytes FROM managed_storage_claim_lineage
                 WHERE repository='migration-repo' AND filesystem_id='migration-fs'
                   AND claim_id='legacy-claim'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(lineage_baseline, 3000);
        let member_count: i64 = coordinator
            .conn
            .query_row(
                "SELECT COUNT(*) FROM managed_storage_claim_group_members
                 WHERE repository='migration-repo' AND group_id='successor-group'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(member_count, 0);
        let lease_state: String = coordinator
            .conn
            .query_row(
                "SELECT state FROM resource_leases WHERE lease_id='legacy-lease'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(lease_state, "active");
    }

    #[test]
    fn managed_storage_unresolved_producer_blocks_root_mutations_and_release() {
        assert_v3_root_mutations_fenced(false);
    }

    #[test]
    fn migrated_v3_settlement_without_proof_remains_root_fenced() {
        assert_v3_root_mutations_fenced(true);
    }

    #[test]
    fn valid_settlement_proof_allows_successor_root_claim_and_lineage() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("proof-settled.db");
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        coordinator
            .activate_managed_storage_schema(
                ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
                    &db,
                    ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
                )
                .unwrap(),
            )
            .unwrap();
        seed_valid_settled_producer(&coordinator.conn);

        coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claims SET state='cleanup_pending',updated_at=316
                 WHERE repository='proof-repo' AND filesystem_id='proof-fs'
                   AND claim_id='proof-claim'",
                [],
            )
            .unwrap();
        coordinator
            .conn
            .execute(
                "UPDATE managed_storage_claim_lineage SET baseline_bytes=3001,updated_at=317
                 WHERE repository='proof-repo' AND filesystem_id='proof-fs'
                   AND claim_id='proof-claim'",
                [],
            )
            .unwrap();
        coordinator
            .conn
            .execute(
                "INSERT INTO managed_storage_claims
                    (repository,filesystem_id,claim_id,request_digest,policy_digest,
                     policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
                     state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
                     created_at,updated_at)
                 VALUES ('proof-repo','proof-fs','successor-claim','request-successor','policy-proof',
                         16384,512,'session-worktree','root-proof','reserved',2048,1024,NULL,NULL,318,319)",
                [],
            )
            .unwrap();
        coordinator
            .conn
            .execute(
                "INSERT INTO managed_storage_claim_lineage
                    (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                     root_instance_id,superseded_by_claim_id,updated_at)
                 VALUES ('proof-repo','proof-fs','successor-claim','proof-claim',3001,
                         'root-instance-proof',NULL,320)",
                [],
            )
            .unwrap();
        coordinator
            .conn
            .execute(
                "INSERT INTO managed_storage_claim_groups
                    (repository,group_id,request_id,lease_id,generation,materialization,
                     root_set_digest,pre_inventory_digest,member_manifest_digest,manifest_digest,
                     member_count,state,receipt_digest,created_at,updated_at)
                 VALUES ('proof-repo','successor-group','successor-request','successor-lease',13,
                         'session-worktree',printf('%064d',34),printf('%064d',35),
                         printf('%064d',36),printf('%064d',37),1,'reserved',NULL,321,322)",
                [],
            )
            .unwrap();
        coordinator
            .conn
            .execute(
                "INSERT INTO managed_storage_claim_group_members
                    (repository,group_id,ordinal,filesystem_id,claim_id,root_identity,
                     claim_request_digest,requested_bytes,reserved_bytes,predecessor_claim_id,
                     baseline_bytes,root_instance_id)
                 VALUES ('proof-repo','successor-group',0,'proof-fs','successor-claim','root-proof',
                         printf('%064d',38),2048,1024,'proof-claim',3001,'root-instance-proof')",
                [],
            )
            .unwrap();

        let group_member_count: i64 = coordinator
            .conn
            .query_row(
                "SELECT COUNT(*) FROM managed_storage_claim_group_members
                 WHERE repository='proof-repo' AND group_id='successor-group'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(group_member_count, 1);
    }

    #[test]
    fn managed_storage_schema_v1_preflight_refuses_v4_without_writes() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        create_managed_schema_fixture(&db, 4);
        let coordinator = HostResourceCoordinator::open(&db).unwrap();
        let bytes_before = std::fs::read(&db).unwrap();
        let entries_before = directory_entries(temp.path());

        // Model the exact v1 reader boundary: the old binary accepted only managed schema 1.
        let error = preflight_existing_store_versions_through(&coordinator.conn, 1).unwrap_err();
        assert!(matches!(
            error,
            HostResourceError::InvalidRequest(message)
                if message.contains("unsupported managed storage schema 4")
        ));
        assert_eq!(std::fs::read(&db).unwrap(), bytes_before);
        assert_eq!(directory_entries(temp.path()), entries_before);
    }

    #[test]
    fn managed_storage_schema_migration_rolls_back_partial_ddl() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let expected_legacy = create_managed_schema_fixture(&db, 1);
        let legacy = Connection::open(&db).unwrap();
        legacy
            .execute_batch(
                "CREATE INDEX managed_storage_groups_by_request
                 ON managed_storage_claims(repository,claim_id);",
            )
            .unwrap();
        drop(legacy);

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        assert!(
            coordinator
                .activate_managed_storage_schema(
                    ManagedStorageSchemaActivationConfirmation::explicitly_confirmed(
                        &db,
                        ManagedStorageSchemaActivationConfirmation::ACKNOWLEDGEMENT,
                    )
                    .unwrap(),
                )
                .is_err()
        );
        drop(coordinator);
        let after = Connection::open(&db).unwrap();
        let managed_version: i64 = after
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(managed_version, 1);
        assert_eq!(migration_snapshot(&after, 1), expected_legacy);
        let created_group: i64 = after
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type='table' AND name IN ('managed_storage_claim_groups',
                                                  'managed_storage_claim_group_members')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(created_group, 0, "partial migration DDL must roll back");
    }

    #[test]
    fn managed_storage_schema_missing_or_noninteger_version_refuses_without_writes() {
        for (name, insert, expected_message) in [
            ("missing", "", "managed storage schema version is missing"),
            (
                "noninteger",
                "INSERT INTO managed_storage_meta VALUES('schema_version','not-an-integer');",
                "managed storage schema version is not an integer",
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let db = temp.path().join(format!("{name}.db"));
            let malformed = Connection::open(&db).unwrap();
            malformed
                .execute_batch(&format!(
                    "CREATE TABLE managed_storage_meta (key TEXT PRIMARY KEY,value INTEGER NOT NULL);{insert}"
                ))
                .unwrap();
            drop(malformed);
            let bytes_before = std::fs::read(&db).unwrap();
            let entries_before = directory_entries(temp.path());

            let error = HostResourceCoordinator::open(&db).err().unwrap();
            assert!(matches!(
                error,
                HostResourceError::InvalidRequest(message) if message.contains(expected_message)
            ));
            assert_eq!(std::fs::read(&db).unwrap(), bytes_before);
            assert_eq!(directory_entries(temp.path()), entries_before);
        }
    }

    #[test]
    fn future_managed_storage_schema_is_refused_before_database_writes() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("future-managed.db");
        let future = Connection::open(&db).unwrap();
        future
            .execute_batch(
                "CREATE TABLE managed_storage_meta (key TEXT PRIMARY KEY,value INTEGER NOT NULL);
             INSERT INTO managed_storage_meta VALUES('schema_version',5);
             CREATE TABLE managed_storage_claims (future_column TEXT);",
            )
            .unwrap();
        drop(future);
        let before = std::fs::read(&db).unwrap();
        let entries_before = directory_entries(temp.path());
        let error = HostResourceCoordinator::open(&db).err().unwrap();
        assert!(
            matches!(error, HostResourceError::InvalidRequest(message) if message.contains("unsupported managed storage schema 5"))
        );
        assert_eq!(std::fs::read(&db).unwrap(), before);
        assert_eq!(directory_entries(temp.path()), entries_before);
        let readonly = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let created: i64 = readonly.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('meta','resource_leases','managed_storage_policies')", [], |row| row.get(0)
        ).unwrap();
        assert_eq!(created, 0);
    }

    #[test]
    fn future_managed_schema_with_wal_refuses_without_changing_database_or_wal() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("future-managed-wal.db");
        let future = Connection::open(&db).unwrap();
        let journal_mode: String = future
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        future.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        future
            .execute_batch(
                "CREATE TABLE managed_storage_meta (key TEXT PRIMARY KEY,value INTEGER NOT NULL);
                 INSERT INTO managed_storage_meta VALUES('schema_version',5);
                 CREATE TABLE future_managed_data (value TEXT);
                 INSERT INTO future_managed_data VALUES('preserve this WAL-backed row');",
            )
            .unwrap();
        let wal = PathBuf::from(format!("{}-wal", db.display()));
        assert!(wal.is_file(), "fixture must retain an existing WAL");
        let db_before = std::fs::read(&db).unwrap();
        let wal_before = std::fs::read(&wal).unwrap();

        let error = match HostResourceCoordinator::open(&db) {
            Err(error) => error,
            Ok(_) => panic!("future managed schema unexpectedly opened"),
        };
        assert!(matches!(
            error,
            HostResourceError::InvalidRequest(message)
                if message.contains("unsupported managed storage schema 5")
        ));
        assert_eq!(std::fs::read(&db).unwrap(), db_before);
        assert_eq!(std::fs::read(&wal).unwrap(), wal_before);
        let version: i64 = future
            .query_row(
                "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 5);
    }

    #[test]
    fn future_host_schema_is_refused_before_managed_storage_is_created() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("future-host.db");
        let future = Connection::open(&db).unwrap();
        future.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY,value INTEGER NOT NULL); INSERT INTO meta VALUES('schema_version',3);").unwrap();
        drop(future);
        let before = std::fs::read(&db).unwrap();
        let error = HostResourceCoordinator::open(&db).err().unwrap();
        assert!(
            matches!(error, HostResourceError::InvalidRequest(message) if message.contains("unsupported host schema 3"))
        );
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    #[test]
    fn managed_storage_row_limit_counts_policies_and_released_claim_tombstones() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let policy = managed_policy("aethyme-main", "device-42", 100, 0);
        let first = managed_claim("first", 1);
        let second_policy = managed_policy("aethyme-main", "device-43", 100, 0);

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        coordinator
            .set_managed_storage_policy_with_row_limit(&policy, 2)
            .unwrap();
        let first_claim = newly_reserved(
            coordinator
                .reserve_managed_storage_with_row_limit(&first, 100, 2)
                .unwrap(),
        );
        assert_eq!(first_claim.state, ManagedStorageClaimState::Reserved);
        coordinator
            .mark_managed_storage_claim_uncertain(&first)
            .unwrap();
        coordinator
            .reconcile_managed_storage_claim(&first, 1, Some("test-instance:first"), true)
            .unwrap();
        coordinator
            .mark_managed_storage_cleanup_pending(&first)
            .unwrap();
        let removal = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            first.repository.clone(),
            first.filesystem_id.clone(),
            first.claim_id.clone(),
            first.root_identity.clone(),
            Some("test-instance:first".into()),
            "receipt-first".into(),
            0,
            true,
        )
        .unwrap();
        coordinator.release_managed_storage_claim(&removal).unwrap();

        assert_eq!(
            existing_claim(
                coordinator
                    .reserve_managed_storage_with_row_limit(&first, 100, 2)
                    .unwrap()
            )
            .state,
            ManagedStorageClaimState::Released
        );
        assert_eq!(
            conflict_code(
                coordinator
                    .set_managed_storage_policy_with_row_limit(&second_policy, 2)
                    .unwrap_err()
            ),
            "managed_storage_ledger_capacity"
        );
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage_with_row_limit(&managed_claim("second", 1), 100, 2,)
                    .unwrap_err()
            ),
            "managed_storage_ledger_capacity"
        );
        coordinator
            .set_managed_storage_policy_with_row_limit(
                &managed_policy("aethyme-main", "device-42", 90, 0),
                2,
            )
            .unwrap();
    }

    #[test]
    fn managed_storage_free_space_probe_is_serialized_and_failure_rolls_back() {
        use std::time::Duration;

        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        coordinator
            .set_managed_storage_policy(&managed_policy("aethyme-main", "device-42", 1_000, 50))
            .unwrap();

        // Writer A completes before B enters its transaction. Its measured use
        // has reduced the injected current free-space reading from 100 to 60.
        let first = managed_claim("space-writer-a", 40);
        newly_reserved(
            coordinator
                .reserve_managed_storage_with_probe(&first, || Ok(100))
                .unwrap(),
        );
        coordinator
            .reconcile_managed_storage_claim(&first, 40, Some("test-instance:space-writer-a"), true)
            .unwrap();

        let second = managed_claim("space-writer-b", 20);
        let competing_connection = Connection::open(&db).unwrap();
        competing_connection.busy_timeout(Duration::ZERO).unwrap();
        let second_error = coordinator
            .reserve_managed_storage_with_probe(&second, || {
                // The sample callback runs while this connection owns
                // BEGIN IMMEDIATE. A competing broker transaction cannot
                // settle between this observation and B's admission decision.
                let error = competing_connection
                    .execute_batch("BEGIN IMMEDIATE")
                    .expect_err("free-space probe ran outside the immediate transaction");
                assert!(matches!(error, rusqlite::Error::SqliteFailure(..)));
                Ok(60)
            })
            .unwrap_err();
        assert_eq!(conflict_code(second_error), "managed_storage_free_reserve");
        assert!(
            coordinator
                .managed_storage_claim("aethyme-main", "device-42", &second.claim_id)
                .unwrap()
                .is_none()
        );

        let third = managed_claim("space-writer-c", 1);
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage_with_probe(&third, || {
                        Err(managed_storage_refusal(
                            "managed_storage_free_bytes_unknown",
                            "injected free-space probe failure",
                        ))
                    })
                    .unwrap_err()
            ),
            "managed_storage_free_bytes_unknown"
        );
        assert!(
            coordinator
                .managed_storage_claim("aethyme-main", "device-42", &third.claim_id)
                .unwrap()
                .is_none()
        );

        // An exact-key retry remains status-only and never requires a fresh
        // filesystem observation.
        assert!(matches!(
            coordinator
                .reserve_managed_storage_with_probe(&first, || {
                    panic!("exact retry unexpectedly sampled free space")
                })
                .unwrap(),
            ManagedStorageReservationResult::Existing(_)
        ));
    }

    #[test]
    fn managed_storage_reservations_are_atomic_idempotent_and_durable() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let policy = managed_policy("aethyme-main", "device-42", 80, 20);
        let first = managed_claim("session-1", 50);
        {
            let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
            coordinator.set_managed_storage_policy(&policy).unwrap();
            let reserved =
                newly_reserved(coordinator.reserve_managed_storage(&first, 200).unwrap());
            assert_eq!(reserved.state, ManagedStorageClaimState::Reserved);
            assert_eq!(reserved.request, first);
            assert_eq!(reserved.policy, policy);
            assert_eq!(
                existing_claim(coordinator.reserve_managed_storage(&first, 1).unwrap()),
                reserved,
            );

            let too_large = managed_claim("session-too-large", 36);
            assert_eq!(
                conflict_code(
                    coordinator
                        .reserve_managed_storage(&too_large, 200)
                        .unwrap_err()
                ),
                "managed_storage_materialization_pending"
            );

            let other_repository = ManagedStorageClaimRequest {
                repository: "another-repository".into(),
                ..managed_claim("other-repository-session", 1)
            };
            coordinator
                .set_managed_storage_policy(&managed_policy(
                    "another-repository",
                    "device-42",
                    100,
                    0,
                ))
                .unwrap();
            assert_eq!(
                conflict_code(
                    coordinator
                        .reserve_managed_storage(&other_repository, 200)
                        .unwrap_err()
                ),
                "managed_storage_materialization_pending"
            );
        }

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let reopened = existing_claim(coordinator.reserve_managed_storage(&first, 1).unwrap());
        assert_eq!(reopened.state, ManagedStorageClaimState::Reserved);
        assert_eq!(reopened.request, first);
        assert_eq!(reopened.policy, policy);

        coordinator
            .reconcile_managed_storage_claim(&first, 45, Some("test-instance:session-1"), true)
            .unwrap();

        let too_large = managed_claim("session-too-large", 36);
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage(&too_large, 200)
                    .unwrap_err()
            ),
            "managed_storage_budget_exceeded"
        );

        let second = managed_claim("session-2", 30);
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage(&second, 49)
                    .unwrap_err()
            ),
            "managed_storage_free_reserve"
        );
        let second = newly_reserved(coordinator.reserve_managed_storage(&second, 50).unwrap());
        assert_eq!(second.state, ManagedStorageClaimState::Reserved);

        coordinator
            .reconcile_managed_storage_claim(
                &second.request,
                30,
                Some("test-instance:session-2"),
                true,
            )
            .unwrap();
        let third = managed_claim("session-3", 6);
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage(&third, 100)
                    .unwrap_err()
            ),
            "managed_storage_budget_exceeded"
        );
    }

    #[test]
    fn uncertain_managed_storage_survives_reopen_and_blocks_admission() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let policy = managed_policy("aethyme-main", "device-42", 100, 0);
        let first = managed_claim("uncertain-session", 40);
        {
            let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
            coordinator.set_managed_storage_policy(&policy).unwrap();
            newly_reserved(coordinator.reserve_managed_storage(&first, 1000).unwrap());
            let unknown = coordinator
                .mark_managed_storage_claim_uncertain(&first)
                .unwrap();
            assert_eq!(unknown.state, ManagedStorageClaimState::Uncertain);
        }

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        let next = managed_claim("next-session", 1);
        assert_eq!(
            conflict_code(
                coordinator
                    .reserve_managed_storage(&next, 1000)
                    .unwrap_err()
            ),
            "managed_storage_inventory_uncertain"
        );
        let measured = coordinator
            .reconcile_managed_storage_claim(&first, 41, Some("test-instance:uncertain"), true)
            .unwrap();
        assert_eq!(measured.state, ManagedStorageClaimState::Charged);
        assert_eq!(measured.measured_bytes, Some(41));
        let next = newly_reserved(coordinator.reserve_managed_storage(&next, 1000).unwrap());
        assert_eq!(next.state, ManagedStorageClaimState::Reserved);
    }

    #[test]
    fn managed_storage_charge_releases_only_after_exact_verified_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        coordinator
            .set_managed_storage_policy(&managed_policy("aethyme-main", "device-42", 100, 0))
            .unwrap();
        let request = managed_claim("cleanup-session", 40);
        newly_reserved(coordinator.reserve_managed_storage(&request, 1000).unwrap());
        coordinator
            .reconcile_managed_storage_claim(&request, 45, Some("test-instance:cleanup"), true)
            .unwrap();
        let pending = coordinator
            .mark_managed_storage_cleanup_pending(&request)
            .unwrap();
        assert_eq!(pending.state, ManagedStorageClaimState::CleanupPending);
        assert_eq!(pending.measured_bytes, Some(45));

        assert_eq!(
            conflict_code(
                VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
                    request.repository.clone(),
                    request.filesystem_id.clone(),
                    request.claim_id.clone(),
                    request.root_identity.clone(),
                    None,
                    "receipt-absent-root".into(),
                    0,
                    true,
                )
                .unwrap_err()
            ),
            "managed_storage_removal_instance_missing"
        );
        assert_eq!(
            conflict_code(
                VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
                    request.repository.clone(),
                    request.filesystem_id.clone(),
                    request.claim_id.clone(),
                    request.root_identity.clone(),
                    Some("test-instance:cleanup".into()),
                    "receipt-incomplete".into(),
                    1,
                    true,
                )
                .unwrap_err()
            ),
            "managed_storage_removal_unverified"
        );
        let wrong_root = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            request.repository.clone(),
            request.filesystem_id.clone(),
            request.claim_id.clone(),
            "different-root".into(),
            Some("test-instance:original".into()),
            "receipt-wrong-root".into(),
            0,
            true,
        )
        .unwrap();
        assert_eq!(
            conflict_code(
                coordinator
                    .release_managed_storage_claim(&wrong_root)
                    .unwrap_err()
            ),
            "managed_storage_root_mismatch"
        );

        let receipt = VerifiedManagedStorageRemoval::after_complete_no_follow_removal(
            request.repository.clone(),
            request.filesystem_id.clone(),
            request.claim_id.clone(),
            request.root_identity.clone(),
            Some("test-instance:cleanup".into()),
            "receipt-complete".into(),
            0,
            true,
        )
        .unwrap();
        let saved_lineage = load_managed_storage_lineage(
            &coordinator.conn,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )
        .unwrap()
        .unwrap();
        coordinator
            .conn
            .execute(
                "DELETE FROM managed_storage_claim_lineage
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![request.repository, request.filesystem_id, request.claim_id],
            )
            .unwrap();
        assert_eq!(
            conflict_code(
                coordinator
                    .release_managed_storage_claim(&receipt)
                    .unwrap_err()
            ),
            "managed_storage_lineage_missing"
        );
        assert_eq!(
            coordinator
                .managed_storage_claim(
                    &request.repository,
                    &request.filesystem_id,
                    &request.claim_id
                )
                .unwrap()
                .unwrap()
                .state,
            ManagedStorageClaimState::CleanupPending
        );
        coordinator
            .conn
            .execute(
                "INSERT INTO managed_storage_claim_lineage
                 (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                  root_instance_id,superseded_by_claim_id,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    request.repository,
                    request.filesystem_id,
                    request.claim_id,
                    saved_lineage.predecessor_claim_id,
                    managed_storage_i64("baseline_bytes", saved_lineage.baseline_bytes).unwrap(),
                    saved_lineage.root_instance_id,
                    saved_lineage.superseded_by_claim_id,
                    now_ms(),
                ],
            )
            .unwrap();
        let released = coordinator.release_managed_storage_claim(&receipt).unwrap();
        assert_eq!(released.state, ManagedStorageClaimState::Released);
        assert_eq!(released.measured_bytes, Some(45));
        assert_eq!(
            coordinator.release_managed_storage_claim(&receipt).unwrap(),
            released
        );
        assert_eq!(
            existing_claim(coordinator.reserve_managed_storage(&request, 0).unwrap()).state,
            ManagedStorageClaimState::Released
        );

        let next = managed_claim("after-cleanup", 100);
        assert_eq!(
            newly_reserved(coordinator.reserve_managed_storage(&next, 100).unwrap()).state,
            ManagedStorageClaimState::Reserved
        );
    }

    #[test]
    fn charged_claim_retry_is_not_a_new_materialization_authorization() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        let request = managed_claim("charged-retry", 20);
        {
            let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
            coordinator
                .set_managed_storage_policy(&managed_policy("aethyme-main", "device-42", 100, 0))
                .unwrap();
            newly_reserved(coordinator.reserve_managed_storage(&request, 1000).unwrap());
            coordinator
                .reconcile_managed_storage_claim(
                    &request,
                    18,
                    Some("test-instance:charged-retry"),
                    true,
                )
                .unwrap();
        }

        let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
        assert!(matches!(
            coordinator.reserve_managed_storage(&request, 1000).unwrap(),
            ManagedStorageReservationResult::Existing(ManagedStorageClaim {
                state: ManagedStorageClaimState::Charged,
                ..
            })
        ));
        let recovered = coordinator
            .managed_storage_claim(
                &request.repository,
                &request.filesystem_id,
                &request.claim_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(recovered.state, ManagedStorageClaimState::Charged);
        assert_eq!(recovered.measured_bytes, Some(18));
    }

    #[test]
    fn concurrent_managed_storage_reservations_serialize_the_cap_check() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host.db");
        {
            let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
            coordinator
                .set_managed_storage_policy(&managed_policy("aethyme-main", "device-42", 100, 0))
                .unwrap();
        }

        let barrier = Arc::new(Barrier::new(2));
        let handles = ["parallel-1", "parallel-2"].map(|claim_id| {
            let db = db.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let mut coordinator = HostResourceCoordinator::open(&db).unwrap();
                let request = managed_claim(claim_id, 60);
                barrier.wait();
                matches!(
                    coordinator.reserve_managed_storage(&request, 1000),
                    Ok(ManagedStorageReservationResult::Created(_))
                )
            })
        });
        let successes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|success| *success)
            .count();
        assert_eq!(successes, 1);
    }

    #[test]
    fn managed_storage_claim_ids_bind_exact_request_contents() {
        let temp = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&temp.path().join("host.db")).unwrap();
        coordinator
            .set_managed_storage_policy(&managed_policy("aethyme-main", "device-42", 100, 0))
            .unwrap();
        let original = managed_claim("same-id", 25);
        newly_reserved(
            coordinator
                .reserve_managed_storage(&original, 1000)
                .unwrap(),
        );
        let changed = managed_claim("same-id", 26);
        assert!(matches!(
            coordinator.reserve_managed_storage(&changed, 1000),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));
    }

    fn workers(units: u32) -> Vec<HostResourceRequirement> {
        vec![HostResourceRequirement {
            key: "workers".into(),
            resource: HostResourceKind::Capacity {
                pool: "workers".into(),
                units,
                limit: 4,
                pressure: None,
            },
        }]
    }

    #[test]
    fn stranded_capacity_refuses_only_a_request_that_can_never_fit() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut leaked = req("leaked", workers(2));
        leaked.holder_pid = None;
        let leaked = c.acquire(&leaked).unwrap();

        // While it is merely active, the holder may still release it: wait.
        assert!(
            c.explain(&req("active-holder", workers(4)))
                .unwrap()
                .wait
                .waitable
        );

        c.conn
            .execute(
                "UPDATE resource_leases SET state='quarantined' WHERE lease_id=?1",
                [&leaked.lease.lease_id],
            )
            .unwrap();

        let explanation = c.explain(&req("whole-pool", workers(4))).unwrap();
        assert!(!explanation.wait.waitable);
        assert_eq!(explanation.wait.reason, ORPHANED_HOLDER_CONFLICT_CODE);
        assert!(
            explanation.wait.action.contains(&format!(
                "reconcile {} --confirm {}",
                leaked.lease.lease_id, leaked.lease.generation
            )),
            "{}",
            explanation.wait.action
        );

        let mut callbacks = 0;
        let error = c
            .acquire_with_wait(
                &req("whole-pool", workers(4)),
                std::time::Duration::from_secs(30),
                |_| callbacks += 1,
            )
            .unwrap_err();
        let HostResourceError::Conflict { code, .. } = error else {
            panic!("a request that cannot fit must conflict");
        };
        assert_eq!(code, ORPHANED_HOLDER_CONFLICT_CODE);
        assert_eq!(callbacks, 0, "it must not enter the wait loop");

        // The units stay reserved, and what still fits is unaffected.
        let fits = c.acquire(&req("fits", workers(2))).unwrap();
        let waits = c.explain(&req("another", workers(2))).unwrap();
        assert!(waits.wait.waitable, "a live holder can still make room");
        c.release(
            &fits.lease.lease_id,
            fits.lease.generation,
            &fits.ownership_token,
        )
        .unwrap();

        c.reconcile(&leaked.lease.lease_id, leaked.lease.generation)
            .unwrap();
        c.acquire(&req("whole-pool-after-reconcile", workers(4)))
            .unwrap();
    }

    fn req(id: &str, resources: Vec<HostResourceRequirement>) -> HostResourceRequest {
        HostResourceRequest {
            schema_version: 1,
            request_id: id.into(),
            repository: "owner/repo".into(),
            worktree_fingerprint: "abc".into(),
            run_id: format!("run-{id}"),
            ttl_seconds: 60,
            holder_pid: Some(std::process::id()),
            resources,
        }
    }
    fn exclusive(name: &str) -> HostResourceRequirement {
        HostResourceRequirement {
            key: "database".into(),
            resource: HostResourceKind::ExclusiveKey { name: name.into() },
        }
    }

    #[cfg(unix)]
    #[test]
    fn durable_state_permissions_protect_ownership_credentials() {
        use std::os::unix::fs::PermissionsExt;

        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("host-state");
        let database = state.join("h.db");
        HostResourceCoordinator::open(&database).unwrap();
        assert_eq!(
            std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&database).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn bundle_is_atomic_and_request_is_idempotent() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let r = req("one", vec![exclusive("db")]);
        let a = c.acquire(&r).unwrap();
        assert_eq!(a, c.acquire(&r).unwrap());
        let r2 = req(
            "two",
            vec![
                HostResourceRequirement {
                    key: "ns".into(),
                    resource: HostResourceKind::Namespace {
                        prefix: "worker".into(),
                    },
                },
                exclusive("db"),
            ],
        );
        assert!(matches!(
            c.acquire(&r2),
            Err(HostResourceError::Conflict { .. })
        ));
        let remaining = c.list(false).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].lease_id, a.lease.lease_id);
        assert_eq!(remaining[0].state, HostLeaseState::Active);
        assert_eq!(remaining[0].allocations.len(), 1);
    }
    #[test]
    fn credentials_fence_release() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let a = c.acquire(&req("one", vec![exclusive("db")])).unwrap();
        assert!(matches!(
            c.release(&a.lease.lease_id, a.lease.generation, "wrong"),
            Err(HostResourceError::OwnershipMismatch(_))
        ));
        assert_eq!(
            c.release(&a.lease.lease_id, a.lease.generation, &a.ownership_token)
                .unwrap()
                .state,
            HostLeaseState::Released
        );
        assert!(c.acquire(&req("two", vec![exclusive("db")])).is_ok());
    }
    #[test]
    fn capacity_is_enforced() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let cap = |id: &str| {
            req(
                id,
                vec![HostResourceRequirement {
                    key: "slot".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "heavy".into(),
                        units: 1,
                        limit: 2,
                        pressure: None,
                    },
                }],
            )
        };
        let a = c.acquire(&cap("one")).unwrap();
        assert_eq!(a.environment()["AETHYME_RESOURCE_SLOT"], "heavy");
        c.acquire(&cap("two")).unwrap();
        assert!(matches!(
            c.acquire(&cap("three")),
            Err(HostResourceError::Conflict { .. })
        ));
    }

    /// Script the host memory reading for the current thread until dropped.
    struct ScriptedMemory;

    impl ScriptedMemory {
        fn set(level: MemoryAdmission) -> Self {
            MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(Some(level)));
            Self
        }
    }

    impl Drop for ScriptedMemory {
        fn drop(&mut self) {
            MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(None));
        }
    }

    fn pressure_capacity(
        id: &str,
        units: u32,
        limit: u32,
        pressure: Option<CapacityPressure>,
    ) -> HostResourceRequest {
        req(
            id,
            vec![HostResourceRequirement {
                key: "slot".into(),
                resource: HostResourceKind::Capacity {
                    pool: "builds".into(),
                    units,
                    limit,
                    pressure,
                },
            }],
        )
    }

    /// Script the work outside the queue for the current thread until dropped.
    struct ScriptedUnqueued;

    impl Drop for ScriptedUnqueued {
        fn drop(&mut self) {
            UNQUEUED_OVERRIDE.with(|cell| cell.set(None));
        }
    }

    #[test]
    fn work_outside_the_queue_leaves_less_room_but_never_blocks_an_empty_pool() {
        let _memory = ScriptedMemory::set(MemoryAdmission::Normal);
        let _unqueued = ScriptedUnqueued;
        UNQUEUED_OVERRIDE.with(|cell| cell.set(Some(3)));
        let temp = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&temp.path().join("h.db")).unwrap();
        let follows = |id, units| pressure_capacity(id, units, 6, Some(CapacityPressure::Memory));
        // Nobody holds the pool, so even a request for all of it starts.
        let whole = c.acquire(&follows("whole", 6)).unwrap();
        c.release(
            &whole.lease.lease_id,
            whole.lease.generation,
            &whole.ownership_token,
        )
        .unwrap();

        c.acquire(&follows("first", 2)).unwrap();
        let refused = c.acquire(&follows("second", 2)).unwrap_err().to_string();
        assert!(refused.contains("outside the queue"), "{refused}");
        c.acquire(&follows("small", 1)).unwrap();
        UNQUEUED_OVERRIDE.with(|cell| cell.set(Some(0)));
        c.acquire(&follows("second", 2)).unwrap();
    }

    #[test]
    fn a_published_count_ends_with_its_watcher() {
        let temp = tempfile::tempdir().unwrap();
        publish_unqueued(temp.path(), 2, 100_000).unwrap();
        assert_eq!(published_units(temp.path(), 103_000), 2);
        assert_eq!(published_units(temp.path(), 116_000), 0);
        publish_unqueued(temp.path(), 0, 104_000).unwrap();
        publish_unqueued(temp.path(), 0, 104_000).unwrap();
        assert_eq!(published_units(temp.path(), 104_000), 0);
    }

    #[test]
    fn pressure_adjusted_limit_halves_at_warning_and_keeps_one_unit_at_critical() {
        for (limit, warning) in [(1, 1), (2, 1), (3, 2), (6, 3), (7, 4), (u32::MAX, 1 << 31)] {
            assert_eq!(
                pressure_adjusted_limit(limit, MemoryAdmission::Normal),
                limit
            );
            assert_eq!(
                pressure_adjusted_limit(limit, MemoryAdmission::Warning),
                warning
            );
            assert_eq!(pressure_adjusted_limit(limit, MemoryAdmission::Critical), 1);
        }
    }

    #[test]
    fn memory_pressure_shrinks_admission_of_a_pool_that_follows_it() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let memory = Some(CapacityPressure::Memory);
        let _scripted = ScriptedMemory::set(MemoryAdmission::Warning);

        // Limit 6 admits 3 units at warning: one 3-unit holder, no second.
        let first = c.acquire(&pressure_capacity("one", 3, 6, memory)).unwrap();
        let refused = c.acquire(&pressure_capacity("two", 3, 6, memory));
        let Err(HostResourceError::Conflict { code, message, .. }) = refused else {
            panic!("expected contention, got {refused:?}");
        };
        // Waitable, so `--wait` retries it, and the reason names the pressure.
        assert_eq!(code, "resource_contention");
        assert!(
            message.contains("host memory pressure is warning"),
            "{message}"
        );
        assert!(message.contains("admits 3/6 units"), "{message}");

        // The same request is admitted once the pressure eases.
        drop(_scripted);
        let _scripted = ScriptedMemory::set(MemoryAdmission::Normal);
        let second = c.acquire(&pressure_capacity("two", 3, 6, memory)).unwrap();
        assert_eq!(second.lease.allocations[0].capacity_limit, Some(6));
        assert_eq!(first.lease.allocations[0].capacity_limit, Some(6));
    }

    #[test]
    fn critical_memory_pressure_still_admits_into_an_empty_pool() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let memory = Some(CapacityPressure::Memory);
        let _scripted = ScriptedMemory::set(MemoryAdmission::Critical);

        // Three units exceed the one unit critical pressure admits, but
        // nobody holds the pool: refusing would stop all work, not slow it.
        let only = c.acquire(&pressure_capacity("one", 3, 6, memory)).unwrap();
        assert!(matches!(
            c.acquire(&pressure_capacity("two", 1, 6, memory)),
            Err(HostResourceError::Conflict { .. })
        ));
        c.release(
            &only.lease.lease_id,
            only.lease.generation,
            &only.ownership_token,
        )
        .unwrap();
        c.acquire(&pressure_capacity("two", 1, 6, memory)).unwrap();
    }

    #[test]
    fn exhausted_memory_starts_nothing_until_some_is_back() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = pressure_capacity("one", 1, 6, Some(CapacityPressure::Memory));
        let scripted = ScriptedMemory::set(MemoryAdmission::Exhausted);
        let refused = c.acquire(&request);
        let Err(HostResourceError::Conflict { code, .. }) = refused else {
            panic!("expected contention, got {refused:?}");
        };
        // Waitable: `--wait` starts it once memory is back.
        assert_eq!(code, "resource_contention");
        drop(scripted);
        let _scripted = ScriptedMemory::set(MemoryAdmission::Critical);
        c.acquire(&request).unwrap();
    }

    #[test]
    fn available_memory_sets_the_admission_level() {
        for (available, level) in [
            (None, MemoryAdmission::Normal),
            (Some(30), MemoryAdmission::Normal),
            (Some(29), MemoryAdmission::Warning),
            (Some(19), MemoryAdmission::Critical),
            (Some(4), MemoryAdmission::Exhausted),
        ] {
            assert_eq!(MemoryAdmission::from_available(available), level);
        }
    }

    #[test]
    fn a_request_that_does_not_follow_pressure_keeps_the_declared_limit() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let _scripted = ScriptedMemory::set(MemoryAdmission::Critical);

        c.acquire(&pressure_capacity("one", 3, 6, None)).unwrap();
        c.acquire(&pressure_capacity("two", 3, 6, None)).unwrap();
        assert!(matches!(
            c.acquire(&pressure_capacity("three", 1, 6, None)),
            Err(HostResourceError::Conflict { .. })
        ));
    }

    #[test]
    fn pressure_is_optional_in_the_request_and_absent_from_its_digest() {
        let plain = pressure_capacity("one", 1, 2, None);
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("pressure"), "{json}");
        let parsed: HostResourceRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, plain);

        let following = pressure_capacity("one", 1, 2, Some(CapacityPressure::Memory));
        let json = serde_json::to_string(&following).unwrap();
        assert!(json.contains(r#""pressure":"memory""#), "{json}");
        let parsed: HostResourceRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, following);
        assert_ne!(
            request_digest(&plain).unwrap(),
            request_digest(&following).unwrap()
        );
    }

    #[test]
    fn same_pool_capacity_requirements_are_summed_for_bundle_admission() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let capacity = |key: &str, units, limit| HostResourceRequirement {
            key: key.into(),
            resource: HostResourceKind::Capacity {
                pool: "workers".into(),
                units,
                limit,
                pressure: None,
            },
        };

        let fitting = req(
            "fitting-bundle",
            vec![capacity("worker-a", 1, 3), capacity("worker-b", 2, 3)],
        );
        let plan = c.plan(&fitting).unwrap();
        assert!(plan.available);
        assert_eq!(plan.proposed.len(), 2);
        let grant = c.acquire(&fitting).unwrap();
        assert_eq!(grant.lease.allocations.len(), 2);
        c.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )
        .unwrap();

        let overfull = req(
            "overfull-bundle",
            vec![capacity("worker-a", 2, 3), capacity("worker-b", 2, 3)],
        );
        let plan = c.plan(&overfull).unwrap();
        assert!(!plan.available);
        assert!(plan.proposed.is_empty());
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].code, "resource_contention");
        assert_eq!(plan.conflicts[0].requested, "workers:4/3");
        assert_eq!(
            conflict_code(c.acquire(&overfull).unwrap_err()),
            "resource_contention"
        );
        assert!(
            c.list(true)
                .unwrap()
                .iter()
                .all(|lease| lease.request_id != "overfull-bundle"),
            "an overfull capacity bundle must not create a lease"
        );
    }

    #[test]
    fn same_pool_capacity_requirements_must_use_one_limit() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = req(
            "mixed-limit-bundle",
            vec![
                HostResourceRequirement {
                    key: "worker-a".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: 1,
                        limit: 4,
                        pressure: None,
                    },
                },
                HostResourceRequirement {
                    key: "worker-b".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: 1,
                        limit: 5,
                        pressure: None,
                    },
                },
            ],
        );

        let plan = c.plan(&request).unwrap();
        assert!(!plan.available);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].code, "capacity_policy_mismatch");
        assert!(plan.conflicts[0].owning_lease.is_none());
        let explanation = c.explain(&request).unwrap();
        assert!(
            explanation.blockers[0]
                .recovery
                .contains("throughout the request")
        );
        assert!(!explanation.wait.waitable);
        assert_eq!(explanation.wait.reason, "capacity_policy_mismatch");
        assert!(explanation.wait.action.contains("throughout the request"));
        assert_eq!(
            conflict_code(c.acquire(&request).unwrap_err()),
            "capacity_policy_mismatch"
        );
        assert!(
            c.list(true)
                .unwrap()
                .iter()
                .all(|lease| lease.request_id != "mixed-limit-bundle"),
            "a capacity-policy mismatch must not create a lease"
        );
    }

    #[test]
    fn same_pool_capacity_total_does_not_wrap() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = req(
            "overflowing-bundle",
            vec![
                HostResourceRequirement {
                    key: "worker-a".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: u32::MAX,
                        limit: u32::MAX,
                        pressure: None,
                    },
                },
                HostResourceRequirement {
                    key: "worker-b".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: 1,
                        limit: u32::MAX,
                        pressure: None,
                    },
                },
            ],
        );

        let plan = c.plan(&request).unwrap();
        assert!(!plan.available);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].code, "resource_contention");
        assert_eq!(plan.conflicts[0].requested, "workers:4294967296/4294967295");
        assert_eq!(
            conflict_code(c.acquire(&request).unwrap_err()),
            "resource_contention"
        );
        assert!(
            c.list(true)
                .unwrap()
                .iter()
                .all(|lease| lease.request_id != "overflowing-bundle"),
            "a capacity total greater than u32::MAX must not wrap into admission"
        );
    }

    #[test]
    fn supervised_capacity_hold_survives_dead_supervisor_before_terminal_proof() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let dead_holder = reaped_pid();
        let request = capacity_request("supervised", "workers", 1, 1, Some(dead_holder));
        let grant = coordinator.acquire_inner(&request, true).unwrap();

        let report = coordinator.reap_dead_holders().unwrap();
        assert_eq!(report.reclaimed_capacity_units, 0);
        assert!(report.leases.is_empty());
        let lease = coordinator.list(false).unwrap().remove(0);
        assert_eq!(lease.holder_pid, Some(dead_holder));
        assert_eq!(lease.state, HostLeaseState::Quarantined);
        assert!(matches!(
            coordinator.acquire(&capacity_request(
                "contender",
                "workers",
                1,
                1,
                Some(std::process::id())
            )),
            Err(HostResourceError::Conflict { .. })
        ));
        assert!(matches!(
            coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token
            ),
            Err(HostResourceError::InvalidRequest(_))
        ));

        let reconciled = coordinator
            .reconcile(&grant.lease.lease_id, grant.lease.generation)
            .unwrap();
        assert_eq!(reconciled.state, HostLeaseState::Released);
        assert!(
            coordinator
                .plan(&capacity_request(
                    "after-reconcile",
                    "workers",
                    1,
                    1,
                    Some(std::process::id())
                ))
                .unwrap()
                .available
        );
    }

    #[cfg(unix)]
    #[test]
    fn supervised_run_does_not_prepare_or_spawn_before_capacity_is_acquired() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        coordinator
            .acquire(&capacity_request(
                "capacity-owner",
                "workers",
                1,
                1,
                Some(std::process::id()),
            ))
            .unwrap();

        let child_marker = t.path().join("child-started");
        let mut environment_prepared = false;
        let result = coordinator.run_supervised_with_environment(
            &capacity_request(
                "blocked-supervised-run",
                "workers",
                1,
                1,
                Some(std::process::id()),
            ),
            std::time::Duration::ZERO,
            &["sh".into(), "-c".into(), "touch \"$CHILD_MARKER\"".into()],
            None,
            t.path(),
            |_| {
                environment_prepared = true;
                Ok(BTreeMap::from([(
                    "CHILD_MARKER".into(),
                    child_marker.to_string_lossy().into_owned(),
                )]))
            },
            |_| {},
        );

        assert!(matches!(
            result,
            Err(HostResourceRunError::Resource(
                HostResourceError::Conflict { .. }
            ))
        ));
        assert!(!environment_prepared);
        assert!(!child_marker.exists());
    }

    // Include SQLite's connection-local write counter as well as the public
    // inventory: recovery may not silently renew or mutate a hidden hold.
    fn recovery_snapshot(
        coordinator: &HostResourceCoordinator,
    ) -> (Vec<HostResourceLease>, i64, i64, i64) {
        (
            coordinator.list(true).unwrap(),
            coordinator
                .conn
                .query_row("SELECT value FROM meta WHERE key='generation'", [], |row| {
                    row.get(0)
                })
                .unwrap(),
            coordinator
                .conn
                .query_row(
                    "SELECT count(*) FROM resource_supervised_capacity_holds",
                    [],
                    |row| row.get(0),
                )
                .unwrap(),
            coordinator
                .conn
                .query_row("SELECT total_changes()", [], |row| row.get(0))
                .unwrap(),
        )
    }

    #[test]
    fn supervised_recovery_after_reopen_preserves_the_exact_grant_without_writes() {
        let t = tempfile::tempdir().unwrap();
        let database = t.path().join("h.db");
        let request = capacity_request(
            "recover-supervised",
            "workers",
            1,
            1,
            Some(std::process::id()),
        );
        let mut coordinator = HostResourceCoordinator::open(&database).unwrap();
        let original = coordinator.acquire_inner(&request, true).unwrap();
        drop(coordinator);
        let coordinator = HostResourceCoordinator::open(&database).unwrap();
        let before = recovery_snapshot(&coordinator);
        for _ in 0..2 {
            assert_eq!(
                coordinator.recover_request_inner(&request, true).unwrap(),
                Some(original.clone())
            );
            assert_eq!(recovery_snapshot(&coordinator), before);
        }
    }

    #[test]
    fn supervised_recovery_requires_the_exact_request_and_digest_mode() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request =
            capacity_request("supervised-mode", "workers", 1, 2, Some(std::process::id()));
        coordinator.acquire_inner(&request, true).unwrap();
        let before = recovery_snapshot(&coordinator);
        assert!(matches!(
            coordinator.recover_request(&request),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));
        let mut changed = request.clone();
        changed.run_id.push_str("-different");
        assert!(matches!(
            coordinator.recover_request_inner(&changed, true),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));
        assert_eq!(recovery_snapshot(&coordinator), before);
        assert!(matches!(
            coordinator.acquire_inner(&request, true),
            Err(HostResourceError::RequestNotActive { .. })
        ));

        let ordinary = capacity_request(
            "ordinary-mode",
            "ordinary-workers",
            1,
            2,
            Some(std::process::id()),
        );
        let grant = coordinator.acquire(&ordinary).unwrap();
        let before = recovery_snapshot(&coordinator);
        assert!(matches!(
            coordinator.recover_request_inner(&ordinary, true),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));
        assert_eq!(coordinator.recover_request(&ordinary).unwrap(), Some(grant));
        assert_eq!(recovery_snapshot(&coordinator), before);
    }

    #[test]
    fn supervised_recovery_of_a_missing_request_does_not_acquire() {
        let t = tempfile::tempdir().unwrap();
        let coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = capacity_request("never-admitted", "workers", 1, 1, None);
        let before = recovery_snapshot(&coordinator);
        assert_eq!(
            coordinator.recover_request_inner(&request, true).unwrap(),
            None
        );
        assert_eq!(coordinator.recover_request(&request).unwrap(), None);
        assert_eq!(recovery_snapshot(&coordinator), before);
    }

    #[test]
    fn supervised_recovery_preserves_quarantine_and_does_not_release_capacity() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = capacity_request(
            "quarantined-recovery",
            "workers",
            1,
            1,
            Some(std::process::id()),
        );
        let original = coordinator.acquire_inner(&request, true).unwrap();
        coordinator
            .quarantine(
                &original.lease.lease_id,
                original.lease.generation,
                &original.ownership_token,
            )
            .unwrap();
        let before = recovery_snapshot(&coordinator);
        let recovered = coordinator
            .recover_request_inner(&request, true)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.lease.state, HostLeaseState::Quarantined);
        assert_eq!(recovered.lease.lease_id, original.lease.lease_id);
        assert_eq!(recovered.lease.generation, original.lease.generation);
        assert_eq!(recovered.ownership_token, original.ownership_token);
        assert_eq!(recovery_snapshot(&coordinator), before);
        assert!(matches!(
            coordinator.release(
                &recovered.lease.lease_id,
                recovered.lease.generation,
                &recovered.ownership_token
            ),
            Err(HostResourceError::InvalidRequest(_))
        ));
        let contender = capacity_request(
            "recovery-contender",
            "workers",
            1,
            1,
            Some(std::process::id()),
        );
        assert!(!coordinator.plan(&contender).unwrap().available);
    }

    #[test]
    fn supervised_recovery_returns_terminal_history_without_reactivating_it() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = capacity_request(
            "terminal-recovery",
            "workers",
            1,
            1,
            Some(std::process::id()),
        );
        let original = coordinator.acquire_inner(&request, true).unwrap();
        let terminal = coordinator
            .release_supervised_verified(
                &original.lease.lease_id,
                original.lease.generation,
                &original.ownership_token,
            )
            .unwrap();
        let before = recovery_snapshot(&coordinator);
        let recovered = coordinator
            .recover_request_inner(&request, true)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.lease, terminal);
        assert_eq!(recovered.lease.state, HostLeaseState::Released);
        assert_eq!(recovered.ownership_token, original.ownership_token);
        assert_eq!(recovery_snapshot(&coordinator), before);
        assert!(matches!(
            coordinator.acquire_inner(&request, true),
            Err(HostResourceError::RequestNotActive { .. })
        ));
    }

    #[test]
    fn supervised_recovery_refuses_a_missing_or_wrong_generation_hold() {
        for wrong_generation in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
            let request = capacity_request(
                "corrupt-recovery",
                "workers",
                1,
                1,
                Some(std::process::id()),
            );
            let grant = coordinator.acquire_inner(&request, true).unwrap();
            // Deliberately corrupt only this isolated fixture's private hold.
            if wrong_generation {
                coordinator.conn.execute("UPDATE resource_supervised_capacity_holds SET generation=generation+1 WHERE lease_id=?1", [&grant.lease.lease_id]).unwrap();
            } else {
                coordinator
                    .conn
                    .execute(
                        "DELETE FROM resource_supervised_capacity_holds WHERE lease_id=?1",
                        [&grant.lease.lease_id],
                    )
                    .unwrap();
            }
            let before = recovery_snapshot(&coordinator);
            assert!(
                matches!(coordinator.recover_request_inner(&request, true), Err(HostResourceError::InvalidRequest(message)) if message == "supervised recovery requires its generation-bound hold")
            );
            assert_eq!(recovery_snapshot(&coordinator), before);
        }
    }

    #[test]
    fn supervised_request_id_cannot_be_replayed_or_cross_modes() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let supervised = capacity_request(
            "supervised-request",
            "supervised-pool",
            1,
            2,
            Some(std::process::id()),
        );
        coordinator.acquire_inner(&supervised, true).unwrap();
        assert!(matches!(
            coordinator.acquire_inner(&supervised, true),
            Err(HostResourceError::RequestNotActive { .. })
        ));
        assert!(matches!(
            coordinator.acquire(&supervised),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));

        let generic = capacity_request(
            "generic-request",
            "generic-pool",
            1,
            2,
            Some(std::process::id()),
        );
        coordinator.acquire(&generic).unwrap();
        assert!(matches!(
            coordinator.acquire_inner(&generic, true),
            Err(HostResourceError::IdempotencyMismatch(_))
        ));
    }

    #[test]
    fn reap_preview_preserves_known_legacy_managed_registries() {
        for version in 1..=3 {
            let temp = tempfile::tempdir().unwrap();
            let db = temp.path().join("legacy.db");
            create_managed_schema_fixture(&db, version);
            let mut writer = Connection::open(&db).unwrap();
            insert_legacy_v1_capacity(&mut writer, "preview", "preview", 1, 4, Some(reaped_pid()))
                .unwrap();
            let before = migration_snapshot(&writer, version);
            drop(writer);
            let reader = HostResourceCoordinator::open_read_only(&db).unwrap();
            let leases = reader.list(true).unwrap();
            assert!(
                !leases.is_empty(),
                "legacy fixture must have retained leases"
            );
            let preview = reader.preview_dead_holders().unwrap();
            assert_eq!(preview.candidates.len(), 1);
            assert_eq!(preview.would_reclaim_capacity_units, 1);
            assert_eq!(reader.list(true).unwrap(), leases);
            assert_eq!(migration_snapshot(&reader.conn, version), before);
        }
    }

    #[test]
    fn reap_preview_refuses_retained_v1_host_store_without_upgrade() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("host-v1.db");
        let mut writer = Connection::open(&db).unwrap();
        writer.execute_batch(SCHEMA).unwrap();
        insert_legacy_v1_capacity(&mut writer, "preview", "preview", 1, 4, Some(reaped_pid()))
            .unwrap();
        drop(writer);
        let reader = HostResourceCoordinator::open_read_only(&db).unwrap();
        let before = reader.list(true).unwrap();
        assert!(reader.preview_dead_holders().is_err());
        assert_eq!(reader.list(true).unwrap(), before);
        assert_eq!(store_schema_version(&reader.conn).unwrap(), 1);
    }

    #[test]
    fn reap_preview_keeps_unsettled_preparation_capacity_fenced() {
        for version in [3, 4] {
            let temp = tempfile::tempdir().unwrap();
            let db = temp.path().join("unsettled.db");
            create_managed_schema_fixture(&db, 2);
            let mut writer = Connection::open(&db).unwrap();
            let dead_holder = reaped_pid();
            // Capacity exists before preparation creates the producer fence.
            writer
                .execute(
                    "INSERT INTO resource_leases
                 (lease_id,request_id,request_digest,repository,worktree_fingerprint,run_id,
                  generation,ownership_token,state,holder_pid,created_at,expires_at,updated_at)
                 VALUES ('legacy-lease','legacy-request','digest','migration-repo','fixture','run',
                         7,'token','active',?1,1,9223372036854775807,1)",
                    [dead_holder],
                )
                .unwrap();
            writer
                .execute(
                    "INSERT INTO resource_allocations
                 (lease_id,resource_key,kind,value,units,capacity_limit)
                 VALUES ('legacy-lease','worker','capacity','preview',1,4)",
                    [],
                )
                .unwrap();
            writer
                .execute_batch(MANAGED_STORAGE_PRODUCER_SCHEMA)
                .unwrap();
            seed_v3_managed_rows(&writer);
            writer
                .execute(
                    "UPDATE managed_storage_meta SET value=3 WHERE key='schema_version'",
                    [],
                )
                .unwrap();
            if version == 4 {
                let tx = writer
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                migrate_managed_storage_schema(&tx).unwrap();
                tx.commit().unwrap();
            }
            drop(writer);
            let reader = HostResourceCoordinator::open_read_only(&db).unwrap();
            let before = reader.list(true).unwrap();
            assert_eq!(
                before.len(),
                1,
                "fixture must retain producer-linked capacity"
            );
            assert_eq!(before[0].allocations.len(), 1);
            let preview = reader.preview_dead_holders().unwrap();
            assert!(
                preview.candidates.is_empty(),
                "v{version}: unsettled preparation is not reclaimable"
            );
            assert_eq!(preview.would_reclaim_capacity_units, 0);
            assert_eq!(reader.list(true).unwrap(), before);
        }
    }

    #[test]
    fn legacy_v1_capacity_reclamation_survives_v2_migration_and_readonly() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("legacy.db");
        let dead_holder = reaped_pid();
        let mut legacy = Connection::open(&path).unwrap();
        legacy.execute_batch(SCHEMA).unwrap();
        insert_legacy_v1_capacity(
            &mut legacy,
            "legacy-dead",
            "legacy-pool",
            1,
            4,
            Some(dead_holder),
        )
        .unwrap();
        legacy
            .execute(
                "INSERT INTO resource_allocations \
                 (lease_id,resource_key,kind,value,units,capacity_limit) \
                 VALUES ('legacy-legacy-dead','database','exclusive_key','legacy-db',NULL,NULL)",
                [],
            )
            .unwrap();
        drop(legacy);

        let readonly = HostResourceCoordinator::open_read_only(&path).unwrap();
        assert!(
            readonly
                .plan(&capacity_request(
                    "readonly-v1-plan",
                    "legacy-pool",
                    1,
                    4,
                    Some(std::process::id())
                ))
                .unwrap()
                .available
        );
        drop(readonly);

        let mut coordinator = HostResourceCoordinator::open(&path).unwrap();
        assert_eq!(store_schema_version(&coordinator.conn).unwrap(), 2);
        let before = coordinator.list(false).unwrap().remove(0);
        assert_eq!(before.holder_pid, Some(dead_holder));
        assert_eq!(before.request_id, "legacy-dead");
        assert_eq!(before.generation, 1);
        let report = coordinator.reap_dead_holders().unwrap();
        assert_eq!(report.reclaimed_capacity_units, 1);
        assert_eq!(report.retained_quarantined_leases, 1);
        let after = coordinator.list(false).unwrap().remove(0);
        assert_eq!(after.holder_pid, Some(dead_holder));
        assert_eq!(after.state, HostLeaseState::Quarantined);
        assert_eq!(after.allocations.len(), 1);
        assert_eq!(after.allocations[0].kind, "exclusive_key");
        drop(coordinator);

        let newer = Connection::open(&path).unwrap();
        newer
            .execute("UPDATE meta SET value=3 WHERE key='schema_version'", [])
            .unwrap();
        drop(newer);
        assert!(matches!(
            HostResourceCoordinator::open_read_only(&path),
            Err(HostResourceError::InvalidRequest(message)) if message.contains("unsupported host schema 3")
        ));
    }

    #[test]
    fn old_open_v1_connection_cannot_release_or_reap_supervised_capacity() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("old-open.db");
        let mut old_connection = Connection::open(&path).unwrap();
        old_connection.execute_batch(SCHEMA).unwrap();
        old_connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
        old_connection
            .pragma_update(None, "journal_mode", "wal")
            .unwrap();

        let mut coordinator = HostResourceCoordinator::open(&path).unwrap();
        let dead_holder = reaped_pid();
        let request = capacity_request("held", "guarded-pool", 1, 2, Some(dead_holder));
        let grant = coordinator.acquire_inner(&request, true).unwrap();
        let (stored_pid, stored_units): (i64, i64) = old_connection
            .query_row(
                "SELECT l.holder_pid,a.units FROM resource_leases l \
                 JOIN resource_allocations a ON a.lease_id=l.lease_id \
                 WHERE l.lease_id=?1 AND a.kind='capacity'",
                [&grant.lease.lease_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_pid as u32, dead_holder);
        assert_eq!(stored_units, 1);
        assert!(holder_process_is_gone(stored_pid));
        // The already-open v1 planner would omit this dead-holder capacity.
        assert_eq!(
            if holder_process_is_gone(stored_pid) {
                0
            } else {
                stored_units
            },
            0
        );

        {
            let tx = old_connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "INSERT INTO resource_reap_observations(lease_id,generation,reaped_at) \
                 VALUES (?1,?2,?3) ON CONFLICT(lease_id) DO NOTHING",
                params![
                    grant.lease.lease_id,
                    grant.lease.generation as i64,
                    now_ms()
                ],
            )
            .unwrap();
            assert!(
                tx.execute(
                    "DELETE FROM resource_allocations WHERE lease_id=?1 AND kind='capacity'",
                    [&grant.lease.lease_id],
                )
                .is_err()
            );
            tx.rollback().unwrap();
        }
        assert!(
            old_connection
                .execute(
                    "DELETE FROM resource_allocations WHERE lease_id=?1 AND kind='capacity'",
                    [&grant.lease.lease_id],
                )
                .is_err()
        );
        assert!(
            old_connection
                .execute(
                    "UPDATE resource_leases SET state='released' WHERE lease_id=?1",
                    [&grant.lease.lease_id],
                )
                .is_err()
        );
        assert!(
            old_connection
                .execute(
                    "UPDATE resource_allocations SET units=0 WHERE lease_id=?1 AND kind='capacity'",
                    [&grant.lease.lease_id],
                )
                .is_err()
        );

        // Disable SQLite's foreign-key check for this statement so the
        // generation-bound trigger, rather than the hold table's FK, proves
        // that an already-open v1 writer cannot delete the held lease.
        old_connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        assert!(
            old_connection
                .execute(
                    "DELETE FROM resource_leases WHERE lease_id=?1",
                    [&grant.lease.lease_id],
                )
                .is_err()
        );
        old_connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();

        let legacy_second = capacity_request(
            "legacy-second",
            "guarded-pool",
            1,
            2,
            Some(std::process::id()),
        );
        insert_legacy_v1_capacity(
            &mut old_connection,
            &legacy_second.request_id,
            "guarded-pool",
            1,
            2,
            legacy_second.holder_pid,
        )
        .unwrap();
        assert!(
            insert_legacy_v1_capacity(
                &mut old_connection,
                "legacy-third",
                "guarded-pool",
                1,
                2,
                Some(std::process::id()),
            )
            .is_err()
        );

        let report = coordinator.reap_dead_holders().unwrap();
        assert_eq!(report.reclaimed_capacity_units, 0);
        assert!(matches!(
            coordinator.acquire(&capacity_request(
                "new-contender",
                "guarded-pool",
                1,
                2,
                Some(std::process::id())
            )),
            Err(HostResourceError::Conflict { .. })
        ));
        assert_eq!(
            old_connection
                .query_row(
                    "SELECT COUNT(*) FROM resource_allocations WHERE lease_id=?1 AND kind='capacity'",
                    [&grant.lease.lease_id],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn authority_loss_kills_a_leader_that_ignores_term_within_the_grace() {
        let t = tempfile::tempdir().unwrap();
        let database = t.path().join("h.db");
        let mut coordinator = HostResourceCoordinator::open(&database).unwrap();
        let request = req("authority-loss", vec![exclusive("authority-loss")]);
        let mut grant = coordinator.acquire(&request).unwrap();
        grant.lease = coordinator
            .quarantine(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();

        let ready_path = t.path().join("term-handler-ready");
        let command = vec![
            "sh".to_string(),
            "-c".to_string(),
            "trap '' TERM; : > \"$1\"; exec sleep 3".to_string(),
            "authority-loss-child".to_string(),
            ready_path.display().to_string(),
        ];
        let environment = BTreeMap::new();
        let mut child = spawn_resource_process(&command, t.path(), &grant, &environment).unwrap();
        let ready_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ready_path.exists() && std::time::Instant::now() < ready_deadline {
            if child.child.try_wait().unwrap().is_some() {
                panic!("owned test child exited before installing its TERM handler");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !ready_path.exists() {
            if child.child.try_wait().unwrap().is_none() {
                let kill_result = signal_unreaped_process_group(&child, libc::SIGKILL);
                let reap_result = wait_for_child_exit(&mut child, AUTHORITY_LOSS_KILL_GRACE);
                assert!(
                    kill_result.is_ok(),
                    "failed to kill the owned test process group"
                );
                assert!(
                    matches!(&reap_result, Ok(Some(_))),
                    "failed to reap the owned test child after readiness timeout: {reap_result:?}"
                );
            }
            panic!("owned test child did not install its TERM handler before the deadline");
        }
        let started = std::time::Instant::now();
        let mut events = Vec::new();
        let status = terminate_after_authority_loss(&mut child, &mut |message| {
            events.push(message.to_string())
        })
        .unwrap()
        .expect("the owned leader must be reaped within the bounded TERM/KILL waits");
        let completion = process_completion(&child, status);

        assert!(
            started.elapsed()
                < AUTHORITY_LOSS_TERM_GRACE
                    + AUTHORITY_LOSS_KILL_GRACE
                    + std::time::Duration::from_secs(2),
            "authority-loss termination exceeded its bounded waits"
        );
        assert_eq!(exit_signal(&completion.status), Some(libc::SIGKILL));
        assert_eq!(completion.process_group, ProcessGroupObservation::Absent);
        assert_eq!(grant.lease.state, HostLeaseState::Quarantined);
        assert!(events.iter().any(|event| event.contains("SIGKILL")));
        assert_eq!(
            coordinator.list(false).unwrap()[0].state,
            HostLeaseState::Quarantined
        );
    }

    #[test]
    fn environment_failure_records_finalization_and_keeps_capacity_quarantined() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = req("environment-failure-phases", vec![exclusive("environment")]);
        let mut phases = Vec::new();
        let error = coordinator
            .run_supervised_with_environment_observed(
                &request,
                std::time::Duration::ZERO,
                &[t.path()
                    .join("nonexistent-child")
                    .to_string_lossy()
                    .into_owned()],
                None,
                t.path(),
                |_| Err(std::io::Error::other("deliberate environment failure")),
                |_| {},
                |phase, _| phases.push(phase),
            )
            .unwrap_err();
        assert!(matches!(error, HostResourceRunError::Environment(_)));
        assert_eq!(
            phases,
            [
                "resource_acquisition",
                "environment_preparation",
                "lease_finalization"
            ]
        );
        assert_eq!(
            coordinator.list(false).unwrap()[0].state,
            HostLeaseState::Quarantined
        );
    }

    #[test]
    fn spawn_failure_records_finalization_and_keeps_capacity_quarantined() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = req("spawn-failure-phases", vec![exclusive("spawn")]);
        let mut phases = Vec::new();
        let error = coordinator
            .run_supervised_with_environment_observed(
                &request,
                std::time::Duration::ZERO,
                &[t.path()
                    .join("nonexistent-child")
                    .to_string_lossy()
                    .into_owned()],
                None,
                t.path(),
                |_| Ok(BTreeMap::new()),
                |_| {},
                |phase, _| phases.push(phase),
            )
            .unwrap_err();
        assert!(matches!(error, HostResourceRunError::Spawn { .. }));
        assert_eq!(
            phases,
            [
                "resource_acquisition",
                "environment_preparation",
                "child_spawn",
                "lease_finalization"
            ]
        );
        assert_eq!(
            coordinator.list(false).unwrap()[0].state,
            HostLeaseState::Quarantined
        );
    }

    #[test]
    fn unconfirmed_authority_loss_termination_quarantines_without_a_status() {
        let t = tempfile::tempdir().unwrap();
        let mut coordinator = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let request = req(
            "unconfirmed-authority-loss",
            vec![exclusive("unknown-status")],
        );
        let mut grant = coordinator.acquire(&request).unwrap();
        let mut events = Vec::new();

        let mut phases = Vec::new();
        let error = quarantine_unconfirmed_termination(
            &mut coordinator,
            &mut grant,
            "the child status remained unavailable after bounded TERM/KILL waits".into(),
            &mut |message| events.push(message.to_string()),
            &mut |phase, _| phases.push(phase),
        );
        assert_eq!(phases, ["lease_finalization"]);

        assert!(matches!(
            error,
            HostResourceRunError::TerminationUnconfirmed {
                ref lease_id,
                ref lease_state,
                ..
            } if lease_id == &grant.lease.lease_id && lease_state == "quarantined"
        ));
        assert_eq!(grant.lease.state, HostLeaseState::Quarantined);
        assert_eq!(
            coordinator.list(false).unwrap()[0].state,
            HostLeaseState::Quarantined
        );
        assert!(
            events
                .iter()
                .any(|event| event.contains("status unavailable"))
        );
    }

    /// Reaped, so the PID is provably absent rather than merely idle.
    fn reaped_pid() -> u32 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    fn whole_pool(id: &str) -> HostResourceRequest {
        req(
            id,
            vec![HostResourceRequirement {
                key: "host-work".into(),
                resource: HostResourceKind::Capacity {
                    pool: "host-work".into(),
                    units: 4,
                    limit: 4,
                    pressure: None,
                },
            }],
        )
    }

    fn capacity_request(
        id: &str,
        pool: &str,
        units: u32,
        limit: u32,
        holder_pid: Option<u32>,
    ) -> HostResourceRequest {
        let mut request = req(
            id,
            vec![HostResourceRequirement {
                key: "workers".into(),
                resource: HostResourceKind::Capacity {
                    pool: pool.into(),
                    units,
                    limit,
                    pressure: None,
                },
            }],
        );
        request.holder_pid = holder_pid;
        request
    }

    fn insert_legacy_v1_capacity(
        conn: &mut Connection,
        request_id: &str,
        pool: &str,
        units: u32,
        limit: u32,
        holder_pid: Option<u32>,
    ) -> Result<(), rusqlite::Error> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation: i64 = tx.query_row(
            "UPDATE meta SET value=value+1 WHERE key='generation' RETURNING value",
            [],
            |row| row.get(0),
        )?;
        let lease_id = format!("legacy-{request_id}");
        tx.execute(
            "INSERT INTO resource_leases \
             (lease_id,request_id,request_digest,repository,worktree_fingerprint,run_id, \
              generation,ownership_token,state,holder_pid,created_at,expires_at,updated_at) \
             VALUES (?1,?2,'legacy-digest','owner/repo','legacy-fingerprint',?2,?3, \
                     'legacy-token','active',?4,1,9223372036854775807,1)",
            params![lease_id, request_id, generation, holder_pid.map(i64::from)],
        )?;
        tx.execute(
            "INSERT INTO resource_allocations \
             (lease_id,resource_key,kind,value,units,capacity_limit) \
             VALUES (?1,'workers','capacity',?2,?3,?4)",
            params![lease_id, pool, i64::from(units), i64::from(limit)],
        )?;
        tx.commit()
    }

    fn slot_and_worktree(id: &str, holder_pid: u32) -> HostResourceRequest {
        let mut request = req(
            id,
            vec![
                HostResourceRequirement {
                    key: "prepush_slot".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "prepush".into(),
                        units: 1,
                        limit: 3,
                        pressure: None,
                    },
                },
                HostResourceRequirement {
                    key: "worktree".into(),
                    resource: HostResourceKind::ExclusiveKey {
                        name: "shared-worktree".into(),
                    },
                },
            ],
        );
        request.holder_pid = Some(holder_pid);
        request
    }

    /// Issue #139: a holder that died without releasing pinned a whole-pool lease
    /// until its TTL, stalling every gate on the machine.
    #[test]
    fn dead_holder_does_not_pin_the_pool_until_expiry() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut leaked = whole_pool("leaked");
        // An hour of TTL left, so expiry cannot be what frees the pool.
        leaked.ttl_seconds = 3_600;
        leaked.holder_pid = Some(reaped_pid());
        c.acquire(&leaked).unwrap();

        c.acquire(&whole_pool("next"))
            .expect("a dead holder must not pin the pool for the rest of its TTL");
    }

    /// The capacity exception must not leak into named resources: a dead holder
    /// may have left a database or directory dirty, so its exclusive key stays
    /// reserved until reconciliation proves cleanup.
    #[test]
    fn dead_holder_still_reserves_its_named_resources_without_waiting() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut leaked = req("leaked", vec![exclusive("shared")]);
        leaked.ttl_seconds = 3_600;
        leaked.holder_pid = Some(reaped_pid());
        let leaked = c.acquire(&leaked).unwrap();

        let explanation = c
            .explain(&req("explained", vec![exclusive("shared")]))
            .unwrap();
        assert!(!explanation.wait.waitable);
        assert_eq!(explanation.wait.reason, ORPHANED_HOLDER_CONFLICT_CODE);

        let mut conflict_callbacks = 0;
        let error = c
            .acquire_with_wait(
                &req("next", vec![exclusive("shared")]),
                std::time::Duration::from_secs(30),
                |_| conflict_callbacks += 1,
            )
            .unwrap_err();
        let HostResourceError::Conflict {
            code,
            message,
            conflicts,
        } = error
        else {
            panic!("a dead holder's exclusive key must stay reserved");
        };
        assert_eq!(code, ORPHANED_HOLDER_CONFLICT_CODE);
        assert_eq!(
            conflict_callbacks, 0,
            "a dead holder must not enter the wait loop"
        );
        assert_eq!(conflicts.len(), 1);
        assert_eq!(
            conflicts[0].owning_lease.as_deref(),
            Some(leaked.lease.lease_id.as_str())
        );
        assert!(
            message.contains("holder process is gone")
                && message.contains(&format!(
                    "aethyme broker advanced resources reconcile {} --confirm {}",
                    leaked.lease.lease_id, leaked.lease.generation
                )),
            "conflict must identify the exact reconciliation action: {message}"
        );
        drop(c);
        let c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let leases = c.list(false).unwrap();
        assert_eq!(
            leases.len(),
            1,
            "the rejected request must not create a lease"
        );
        let retained = leases
            .into_iter()
            .find(|lease| lease.lease_id == leaked.lease.lease_id)
            .unwrap();
        assert_eq!(retained.state, HostLeaseState::Quarantined);
        assert_eq!(retained.allocations.len(), 1);
        assert_eq!(retained.allocations[0].value, "shared");
    }

    #[test]
    fn orphaned_exclusive_refusal_commits_safe_capacity_reclaim_only() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("h.db");
        let mut c = HostResourceCoordinator::open(&path).unwrap();
        let mut dead_owner = capacity_request("dead-owner", "workers", 1, 1, Some(reaped_pid()));
        dead_owner.resources.push(exclusive("shared"));
        let dead_owner = c.acquire(&dead_owner).unwrap();
        assert_eq!(dead_owner.lease.allocations.len(), 2);

        let mut rejected = capacity_request("rejected", "workers", 1, 1, None);
        rejected.resources.push(exclusive("shared"));
        let error = c.acquire(&rejected).unwrap_err();
        let HostResourceError::Conflict { code, .. } = error else {
            panic!("the dead exclusive key must refuse the bundle");
        };
        assert_eq!(code, ORPHANED_HOLDER_CONFLICT_CODE);

        drop(c);
        let c = HostResourceCoordinator::open(&path).unwrap();
        let leases = c.list(true).unwrap();
        assert_eq!(
            leases.len(),
            1,
            "the rejected bundle must not create a lease"
        );
        let retained = &leases[0];
        assert_eq!(retained.lease_id, dead_owner.lease.lease_id);
        assert_eq!(retained.state, HostLeaseState::Quarantined);
        assert_eq!(retained.allocations.len(), 1);
        assert_eq!(retained.allocations[0].kind, "exclusive_key");
        assert_eq!(retained.allocations[0].value, "shared");
    }

    #[test]
    fn capacity_policy_mismatch_does_not_commit_orphan_quarantine() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        c.acquire(&capacity_request(
            "live-capacity",
            "workers",
            1,
            2,
            Some(std::process::id()),
        ))
        .unwrap();
        let mut dead_exclusive = req("dead-exclusive", vec![exclusive("shared")]);
        dead_exclusive.holder_pid = Some(reaped_pid());
        let dead_exclusive = c.acquire(&dead_exclusive).unwrap();

        let mut request = req(
            "mismatched-bundle",
            vec![
                exclusive("shared"),
                HostResourceRequirement {
                    key: "workers".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: 1,
                        limit: 3,
                        pressure: None,
                    },
                },
            ],
        );
        request.holder_pid = Some(std::process::id());
        let error = c.acquire(&request).unwrap_err();
        let HostResourceError::Conflict {
            code, conflicts, ..
        } = error
        else {
            panic!("the pool policy mismatch must refuse the bundle");
        };
        assert_eq!(code, "capacity_policy_mismatch");
        assert!(conflicts.iter().any(|conflict| {
            conflict.code == ORPHANED_HOLDER_CONFLICT_CODE
                && conflict.owning_lease.as_deref() == Some(dead_exclusive.lease.lease_id.as_str())
        }));
        let retained = c
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == dead_exclusive.lease.lease_id)
            .unwrap();
        assert_eq!(retained.state, HostLeaseState::Active);
        assert_eq!(retained.allocations.len(), 1);
        assert_eq!(retained.allocations[0].value, "shared");
    }

    #[test]
    fn dead_holder_conflict_precedes_waitable_conflicts_in_a_bundle() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut dead_key = req("dead-key", vec![exclusive("shared")]);
        dead_key.holder_pid = Some(reaped_pid());
        let dead_key = c.acquire(&dead_key).unwrap();
        c.acquire(&whole_pool("live-capacity")).unwrap();

        let mut request = req(
            "bundle",
            vec![
                exclusive("shared"),
                HostResourceRequirement {
                    key: "host-work".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "host-work".into(),
                        units: 1,
                        limit: 4,
                        pressure: None,
                    },
                },
            ],
        );
        request.holder_pid = Some(std::process::id());
        let mut conflict_callbacks = 0;
        let error = c
            .acquire_with_wait(&request, std::time::Duration::from_secs(30), |_| {
                conflict_callbacks += 1
            })
            .unwrap_err();
        let HostResourceError::Conflict {
            code, conflicts, ..
        } = error
        else {
            panic!("the bundle must remain blocked by both existing leases");
        };
        assert_eq!(code, ORPHANED_HOLDER_CONFLICT_CODE);
        assert_eq!(conflict_callbacks, 0);
        assert!(conflicts.iter().any(|conflict| {
            conflict.code == ORPHANED_HOLDER_CONFLICT_CODE
                && conflict.owning_lease.as_deref() == Some(dead_key.lease.lease_id.as_str())
        }));
        assert!(conflicts.iter().any(|conflict| {
            conflict.kind == "capacity" && conflict.code == "resource_contention"
        }));
    }

    #[test]
    fn dead_capacity_and_tcp_holders_do_not_make_a_bundle_unwaitable() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();

        let dead_capacity =
            capacity_request("supervised-dead", "supervised", 1, 4, Some(reaped_pid()));
        c.acquire_inner(&dead_capacity, true).unwrap();
        c.acquire(&capacity_request(
            "live-capacity",
            "supervised",
            3,
            4,
            Some(std::process::id()),
        ))
        .unwrap();
        let next_capacity = capacity_request(
            "next-capacity",
            "supervised",
            1,
            4,
            Some(std::process::id()),
        );
        let capacity_explanation = c.explain(&next_capacity).unwrap();
        assert!(capacity_explanation.wait.waitable);
        assert_eq!(capacity_explanation.wait.reason, "resource_contention");
        let mut capacity_callbacks = 0;
        let capacity_error = c
            .acquire_with_wait(
                &next_capacity,
                std::time::Duration::from_millis(250),
                |_| capacity_callbacks += 1,
            )
            .unwrap_err();
        assert_eq!(conflict_code(capacity_error), "resource_contention");
        assert!(
            capacity_callbacks > 0,
            "the live capacity holder may release enough units for this request"
        );

        let (dead_port, live_port) = adjacent_bindable_ports();
        let mut dead_port_request = req(
            "dead-port",
            vec![HostResourceRequirement {
                key: "port".into(),
                resource: HostResourceKind::TcpPort {
                    start: dead_port,
                    end: dead_port,
                },
            }],
        );
        dead_port_request.holder_pid = Some(reaped_pid());
        let dead_port_lease = c.acquire(&dead_port_request).unwrap();
        let live_listener =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, live_port)).unwrap();
        let next_port = req(
            "next-port",
            vec![HostResourceRequirement {
                key: "port-range".into(),
                resource: HostResourceKind::TcpPort {
                    start: dead_port,
                    end: live_port,
                },
            }],
        );
        let tcp_explanation = c.explain(&next_port).unwrap();
        assert!(tcp_explanation.wait.waitable);
        assert_eq!(tcp_explanation.wait.reason, "resource_contention");
        let mut tcp_callbacks = 0;
        let tcp_error = c
            .acquire_with_wait(&next_port, std::time::Duration::from_millis(250), |_| {
                tcp_callbacks += 1
            })
            .unwrap_err();
        assert_eq!(conflict_code(tcp_error), "resource_contention");
        assert!(
            tcp_callbacks > 0,
            "the live listener may release another port in the requested range"
        );
        let retained_dead_port = c
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == dead_port_lease.lease.lease_id)
            .unwrap();
        assert_eq!(
            retained_dead_port.state,
            HostLeaseState::Active,
            "a retryable TCP contention refusal rolls back the opportunistic quarantine sweep"
        );
        assert_eq!(
            retained_dead_port.allocations, dead_port_lease.lease.allocations,
            "the refused request must not quietly release the dead holder's named TCP allocation"
        );
        drop(live_listener);
    }

    fn adjacent_bindable_ports() -> (u16, u16) {
        for _ in 0..8 {
            let anchor = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
            let pivot = anchor.local_addr().unwrap().port();
            drop(anchor);
            let first = pivot.saturating_sub(64).max(1_024);
            let last = pivot.saturating_add(64).min(u16::MAX - 1);
            for port in first..=last {
                let Ok(first_listener) =
                    TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
                else {
                    continue;
                };
                let Ok(second_listener) =
                    TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port + 1))
                else {
                    continue;
                };
                drop(second_listener);
                drop(first_listener);
                return (port, port + 1);
            }
        }
        panic!("could not find a free adjacent TCP port pair for the test");
    }

    /// #1235: several ports over one range in one bundle are distinct, in
    /// the plan and the grant; a range too narrow for all of them is refused
    /// whole, never granted with a duplicate.
    #[test]
    fn ports_in_one_bundle_are_distinct_or_refused_together() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let (first, second) = adjacent_bindable_ports();
        let ports = |id: &str, keys: &[&str]| {
            req(
                id,
                keys.iter()
                    .map(|key| HostResourceRequirement {
                        key: (*key).into(),
                        resource: HostResourceKind::TcpPort {
                            start: first,
                            end: second,
                        },
                    })
                    .collect(),
            )
        };
        let values = |allocations: &[HostResourceAllocation]| {
            let mut values: Vec<String> = allocations.iter().map(|a| a.value.clone()).collect();
            values.sort();
            values
        };
        let expected = vec![first.to_string(), second.to_string()];

        let pair = ports("pair", &["port_api", "port_db"]);
        let plan = c.plan(&pair).unwrap();
        assert!(plan.available, "{plan:?}");
        assert_eq!(values(&plan.proposed), expected);
        let grant = c.acquire(&pair).unwrap();
        assert_eq!(values(&grant.lease.allocations), expected);
        c.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )
        .unwrap();

        let three = ports("three", &["port_api", "port_db", "port_web"]);
        let plan = c.plan(&three).unwrap();
        assert!(!plan.available, "{plan:?}");
        let error = c.acquire(&three).unwrap_err();
        assert_eq!(conflict_code(error), "resource_contention");
        assert!(c.list(false).unwrap().is_empty(), "nothing was granted");
    }

    #[test]
    fn capacity_policy_mismatch_keeps_precedence_and_its_original_owner() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut dead_key = req("dead-key", vec![exclusive("shared")]);
        dead_key.holder_pid = Some(reaped_pid());
        c.acquire(&dead_key).unwrap();
        let live_capacity =
            capacity_request("live-capacity", "workers", 1, 4, Some(std::process::id()));
        let capacity_lease = c.acquire(&live_capacity).unwrap();

        let request = req(
            "bundle",
            vec![
                exclusive("shared"),
                HostResourceRequirement {
                    key: "workers".into(),
                    resource: HostResourceKind::Capacity {
                        pool: "workers".into(),
                        units: 1,
                        limit: 5,
                        pressure: None,
                    },
                },
            ],
        );
        let error = c.acquire(&request).unwrap_err();
        let HostResourceError::Conflict {
            code, conflicts, ..
        } = error
        else {
            panic!("both the dead key and mismatched pool policy must block the bundle");
        };
        assert_eq!(code, "capacity_policy_mismatch");
        assert!(conflicts.iter().any(|conflict| {
            conflict.code == ORPHANED_HOLDER_CONFLICT_CODE && conflict.kind == "exclusive_key"
        }));
        let policy_conflict = conflicts
            .iter()
            .find(|conflict| conflict.code == "capacity_policy_mismatch")
            .unwrap();
        assert_eq!(
            policy_conflict.owning_lease.as_deref(),
            Some(capacity_lease.lease.lease_id.as_str())
        );
    }

    #[test]
    fn unknown_holder_pid_keeps_ordinary_contention_waitable() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut holder = req("unknown-holder", vec![exclusive("shared")]);
        holder.holder_pid = None;
        c.acquire(&holder).unwrap();

        let mut callbacks = 0;
        let error = c
            .acquire_with_wait(
                &req("next", vec![exclusive("shared")]),
                std::time::Duration::from_millis(250),
                |_| callbacks += 1,
            )
            .unwrap_err();
        assert_eq!(conflict_code(error), "resource_contention");
        assert!(
            callbacks > 0,
            "an unknown holder must retain ordinary retry behavior"
        );
    }

    #[test]
    fn independent_reaper_reclaims_dead_capacity_but_keeps_named_lease_diagnosable() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let holder_pid = reaped_pid();
        let leaked = slot_and_worktree("leaked", holder_pid);
        let grant = c.acquire(&leaked).unwrap();
        c.quarantine(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )
        .unwrap();

        let report = c.reap_dead_holders().unwrap();
        assert_eq!(report.dead_holders_seen, 1);
        assert_eq!(report.reclaimed_capacity_units, 1);
        assert_eq!(report.released_leases, 0);
        assert_eq!(report.retained_quarantined_leases, 1);
        assert_eq!(report.leases[0].holder_pid, holder_pid);
        assert_eq!(report.leases[0].state, HostLeaseState::Quarantined);

        let second = c.reap_dead_holders().unwrap();
        assert_eq!(second.dead_holders_seen, 0);
        assert_eq!(second.reclaimed_capacity_units, 0);
        assert_eq!(second.released_leases, 0);
        assert_eq!(second.retained_quarantined_leases, 0);
        assert!(second.leases.is_empty());

        let retained = c
            .list(false)
            .unwrap()
            .into_iter()
            .find(|lease| lease.lease_id == grant.lease.lease_id)
            .unwrap();
        assert_eq!(retained.state, HostLeaseState::Quarantined);
        assert_eq!(retained.allocations.len(), 1);
        assert_eq!(retained.allocations[0].kind, "exclusive_key");

        let explanation = c
            .explain(&slot_and_worktree("next", std::process::id()))
            .unwrap();
        assert_eq!(explanation.proposed.len(), 1);
        assert_eq!(explanation.blockers.len(), 1);
        let blocker = &explanation.blockers[0];
        assert!(blocker.conflict.reason.contains(&grant.lease.lease_id));
        assert!(
            blocker
                .conflict
                .reason
                .contains(&format!("holder PID {holder_pid}"))
        );
        assert!(blocker.conflict.reason.contains("process is gone"));
        assert!(
            blocker
                .conflict
                .reason
                .contains(&format!("--confirm {}", grant.lease.generation))
        );
        assert!(!explanation.wait.waitable);
        assert!(explanation.wait.action.contains(&grant.lease.lease_id));
    }

    #[test]
    fn independent_reaper_reports_named_only_dead_holder_once() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let holder_pid = reaped_pid();
        let mut request = req("named-only", vec![exclusive("shared")]);
        request.holder_pid = Some(holder_pid);
        let grant = c.acquire(&request).unwrap();
        c.quarantine(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )
        .unwrap();

        let report = c.reap_dead_holders().unwrap();
        assert_eq!(report.dead_holders_seen, 1);
        assert_eq!(report.reclaimed_capacity_units, 0);
        assert_eq!(report.released_leases, 0);
        assert_eq!(report.retained_quarantined_leases, 1);
        assert_eq!(report.leases.len(), 1);
        assert_eq!(report.leases[0].lease_id, grant.lease.lease_id);
        assert_eq!(report.leases[0].generation, grant.lease.generation);
        assert_eq!(report.leases[0].holder_pid, holder_pid);
        assert_eq!(report.leases[0].capacity_units, 0);
        assert_eq!(report.leases[0].state, HostLeaseState::Quarantined);

        let second = c.reap_dead_holders().unwrap();
        assert_eq!(second.dead_holders_seen, 0);
        assert!(second.leases.is_empty());
    }

    /// The reclaim must not be so eager that it revokes a lease from a running
    /// holder; only a provably absent process is reclaimed.
    #[test]
    fn live_holder_keeps_its_capacity() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut held = whole_pool("held");
        held.holder_pid = Some(std::process::id());
        c.acquire(&held).unwrap();

        assert!(matches!(
            c.acquire(&whole_pool("next")),
            Err(HostResourceError::Conflict { .. })
        ));
    }

    #[test]
    fn invalid_request_never_writes() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let mut r = req("bad", vec![exclusive("db")]);
        r.ttl_seconds = 1;
        assert!(matches!(
            c.acquire(&r),
            Err(HostResourceError::InvalidRequest(_))
        ));
        assert!(c.list(true).unwrap().is_empty());
    }

    #[test]
    fn independent_connections_cannot_acquire_the_same_exclusive_key() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("h.db");
        let first = HostResourceCoordinator::open(&path).unwrap();
        let second = HostResourceCoordinator::open(&path).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles = [(first, "one"), (second, "two")].map(|(mut coordinator, id)| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                coordinator.acquire(&req(id, vec![exclusive("shared")]))
            })
        });
        let results = handles.map(|handle| handle.join().unwrap());
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(HostResourceError::Conflict { .. })))
                .count(),
            1
        );
    }

    #[test]
    fn bounded_wait_acquires_after_the_owner_releases() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("h.db");
        let mut owner = HostResourceCoordinator::open(&path).unwrap();
        let grant = owner
            .acquire(&req("owner", vec![exclusive("shared")]))
            .unwrap();
        let mut waiter = HostResourceCoordinator::open(&path).unwrap();
        let waited = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = waited.clone();
        let handle = std::thread::spawn(move || {
            waiter.acquire_with_wait(
                &req("waiter", vec![exclusive("shared")]),
                std::time::Duration::from_secs(2),
                |_| {
                    observed.store(true, std::sync::atomic::Ordering::SeqCst);
                },
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        owner
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
        assert!(handle.join().unwrap().is_ok());
        assert!(waited.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn bounded_wait_times_out_with_the_original_conflict() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("h.db");
        let mut owner = HostResourceCoordinator::open(&path).unwrap();
        owner
            .acquire(&req("owner", vec![exclusive("shared")]))
            .unwrap();
        let mut waiter = HostResourceCoordinator::open(&path).unwrap();
        let started = std::time::Instant::now();
        let result = waiter.acquire_with_wait(
            &req("waiter", vec![exclusive("shared")]),
            std::time::Duration::from_millis(50),
            |_| {},
        );
        assert!(matches!(result, Err(HostResourceError::Conflict { .. })));
        assert!(started.elapsed() >= std::time::Duration::from_millis(50));
    }

    #[test]
    fn expiry_quarantines_until_generation_confirmed_reconciliation() {
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();
        let grant = c.acquire(&req("one", vec![exclusive("shared")])).unwrap();
        c.conn
            .execute(
                "UPDATE resource_leases SET expires_at = 0 WHERE lease_id = ?1",
                [&grant.lease.lease_id],
            )
            .unwrap();
        assert!(matches!(
            c.acquire(&req("two", vec![exclusive("shared")])),
            Err(HostResourceError::Conflict { .. })
        ));
        assert_eq!(c.list(false).unwrap()[0].state, HostLeaseState::Quarantined);
        assert!(matches!(
            c.reconcile(&grant.lease.lease_id, grant.lease.generation + 1),
            Err(HostResourceError::GenerationMismatch { .. })
        ));
        c.reconcile(&grant.lease.lease_id, grant.lease.generation)
            .unwrap();
        assert!(c.acquire(&req("three", vec![exclusive("shared")])).is_ok());
    }

    #[test]
    fn resource_lease_candidates_include_expiry_boundary_and_skip_active_or_released() {
        const NOW: i64 = 100;
        let t = tempfile::tempdir().unwrap();
        let mut c = HostResourceCoordinator::open(&t.path().join("h.db")).unwrap();

        let boundary = c
            .acquire(&req("boundary", vec![exclusive("boundary")]))
            .unwrap();
        let future = c
            .acquire(&req("future", vec![exclusive("future")]))
            .unwrap();
        let quarantined = c
            .acquire(&req("quarantined", vec![exclusive("quarantined")]))
            .unwrap();
        c.quarantine(
            &quarantined.lease.lease_id,
            quarantined.lease.generation,
            &quarantined.ownership_token,
        )
        .unwrap();
        let released = c
            .acquire(&req("released", vec![exclusive("released")]))
            .unwrap();
        c.release(
            &released.lease.lease_id,
            released.lease.generation,
            &released.ownership_token,
        )
        .unwrap();

        for include_released in [true, false] {
            let mut expected = vec![&boundary.lease, &future.lease, &quarantined.lease];
            if include_released {
                expected.push(&released.lease);
            }
            for leases in [
                c.list(include_released).unwrap(),
                c.list_until(include_released, 10, || false)
                    .unwrap()
                    .unwrap(),
            ] {
                assert!(
                    leases
                        .iter()
                        .map(|l| &l.lease_id)
                        .eq(expected.iter().map(|l| &l.lease_id))
                );
            }
        }

        c.conn
            .execute(
                "UPDATE resource_leases SET expires_at=?1 WHERE lease_id=?2",
                rusqlite::params![NOW, boundary.lease.lease_id.as_str()],
            )
            .unwrap();
        c.conn
            .execute(
                "UPDATE resource_leases SET expires_at=?1 WHERE lease_id=?2",
                rusqlite::params![NOW + 1, future.lease.lease_id.as_str()],
            )
            .unwrap();

        let leases = c.quarantined_leases_at(NOW).unwrap();
        let ids = leases
            .iter()
            .map(|lease| lease.lease_id.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![
                boundary.lease.lease_id.clone(),
                quarantined.lease.lease_id.clone()
            ]
        );
        assert!(
            leases
                .iter()
                .all(|lease| lease.state == HostLeaseState::Quarantined)
        );
        assert!(leases.iter().all(|lease| lease.allocations.len() == 1));
    }

    /// A holder that exited but was never reaped answers signal 0; it can
    /// never renew or release, so its lease must read as stranded, not held.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_zombie_holder_is_gone() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i64::from(child.id());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while crate::broker::pid_alive(pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: signal 0 only probes; an unreaped zombie still answers it.
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
        assert!(holder_process_is_gone(pid));
        child.wait().unwrap();
        assert!(!holder_process_is_gone(i64::from(std::process::id())));
    }
}

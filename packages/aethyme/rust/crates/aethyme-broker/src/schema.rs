//! Schema v1 for `.aethyme/broker.db`, plus migration machinery.
//!
//! Migration rules:
//! - `meta.schema_version` records the applied version; migrations run in
//!   order inside one transaction per version.
//! - Migrations are append-only: never edit an entry in [`MIGRATIONS`],
//!   only add new ones.
//! - A version number names a migration only once it is on the default
//!   branch. A build from an unmerged branch may have stamped the same number
//!   onto a real database with different contents (2026-10-07: #564's "v48"
//!   added `agent_provenance_json`, so #611's v48 tables were skipped and
//!   #613's v49 then failed with "duplicate column name"). Migrations from
//!   v48 on are therefore applied idempotently, and every open runs a repair
//!   pass that re-creates their objects when a database claims the version
//!   but lacks them. Identity-bearing v54 binding state is intentionally not
//!   repairable. Never point a dev build at a real broker database.
//! - `meta.min_compatible_schema` records the oldest schema version whose
//!   binaries may still read and write the database. A binary older than the
//!   database opens it without migrating when its own [`SCHEMA_VERSION`] is at
//!   least that value, and otherwise fails with [`BrokerError::SchemaTooNew`].
//!   Raise [`MIN_COMPATIBLE_SCHEMA`] in the same change as a migration older
//!   writers cannot tolerate, or when older writer behavior would violate a
//!   new durable-data invariant. Structural examples include a renamed or
//!   dropped column, a new `NOT NULL` column without a default, or a changed
//!   constraint. New tables, indexes and nullable/defaulted columns alone leave
//!   it unchanged.
//! - Rows of the `events` table are not rewritten, but they are deleted: by
//!   `gc apply`, by the record-retention worker (observational kinds only)
//!   and by `events prune`. Each row carries its own `schema_version`
//!   ([`EVENTS_SCHEMA_VERSION`]) so old rows stay interpretable after the
//!   event contract evolves.

use crate::error::BrokerError;
use rusqlite::Connection;

mod collaboration_fence;
mod compatibility;
mod compatibility_floor;
mod migration_registry;
mod migrations_v01_v16;
mod migrations_v17_v29;
mod migrations_v30_v46;
mod migrations_v47_v58;
mod migrations_v59_v68;
mod object_probes;
mod repairs;
mod runner;

pub use collaboration_fence::CollaborationFence;
pub use collaboration_fence::collaboration_fence;
pub use collaboration_fence::raise_collaboration_fence;
pub use compatibility::newer_schema_is_compatible;
pub(crate) use compatibility::require_live_schema_compatible;
pub(crate) use compatibility::schema_is_compatible_with;
use compatibility_floor::compatibility_floor_for_migration;
use compatibility_floor::record_min_compatible_schema;
pub(crate) use compatibility_floor::record_min_compatible_schema_floor;
use migration_registry::COLUMN_ONLY_MIGRATIONS;
use migration_registry::COLUMN_REPAIRS;
use migration_registry::INDEX_REPAIRS;
use migration_registry::MIGRATIONS;
use migration_registry::TABLE_MIGRATIONS;
use migration_registry::TRIGGER_MIGRATIONS;
pub(crate) use migrations_v01_v16::MIGRATION_V1;
use migrations_v01_v16::MIGRATION_V2;
use migrations_v01_v16::MIGRATION_V3;
use migrations_v01_v16::MIGRATION_V4;
use migrations_v01_v16::MIGRATION_V5;
use migrations_v01_v16::MIGRATION_V6;
use migrations_v01_v16::MIGRATION_V7;
use migrations_v01_v16::MIGRATION_V8;
use migrations_v01_v16::MIGRATION_V9;
use migrations_v01_v16::MIGRATION_V10;
use migrations_v01_v16::MIGRATION_V11;
use migrations_v01_v16::MIGRATION_V12;
use migrations_v01_v16::MIGRATION_V13;
use migrations_v01_v16::MIGRATION_V14;
use migrations_v01_v16::MIGRATION_V15;
use migrations_v01_v16::MIGRATION_V16;
use migrations_v17_v29::MIGRATION_V17;
use migrations_v17_v29::MIGRATION_V18;
use migrations_v17_v29::MIGRATION_V19;
use migrations_v17_v29::MIGRATION_V20;
use migrations_v17_v29::MIGRATION_V21;
use migrations_v17_v29::MIGRATION_V22;
use migrations_v17_v29::MIGRATION_V23;
use migrations_v17_v29::MIGRATION_V24;
use migrations_v17_v29::MIGRATION_V25;
use migrations_v17_v29::MIGRATION_V26;
use migrations_v17_v29::MIGRATION_V27;
use migrations_v17_v29::MIGRATION_V28;
use migrations_v17_v29::MIGRATION_V29;
use migrations_v30_v46::MIGRATION_V30;
use migrations_v30_v46::MIGRATION_V31;
use migrations_v30_v46::MIGRATION_V32;
use migrations_v30_v46::MIGRATION_V33;
use migrations_v30_v46::MIGRATION_V34;
use migrations_v30_v46::MIGRATION_V35;
use migrations_v30_v46::MIGRATION_V36;
use migrations_v30_v46::MIGRATION_V37;
use migrations_v30_v46::MIGRATION_V38;
use migrations_v30_v46::MIGRATION_V39;
use migrations_v30_v46::MIGRATION_V40;
use migrations_v30_v46::MIGRATION_V41;
use migrations_v30_v46::MIGRATION_V42;
use migrations_v30_v46::MIGRATION_V43;
use migrations_v30_v46::MIGRATION_V44;
use migrations_v30_v46::MIGRATION_V45;
use migrations_v30_v46::MIGRATION_V46;
use migrations_v47_v58::MIGRATION_V47;
use migrations_v47_v58::MIGRATION_V48;
use migrations_v47_v58::MIGRATION_V49;
use migrations_v47_v58::MIGRATION_V50;
use migrations_v47_v58::MIGRATION_V51;
use migrations_v47_v58::MIGRATION_V52;
use migrations_v47_v58::MIGRATION_V53;
use migrations_v47_v58::MIGRATION_V54;
use migrations_v47_v58::MIGRATION_V55;
use migrations_v47_v58::MIGRATION_V56;
use migrations_v47_v58::MIGRATION_V57;
use migrations_v47_v58::MIGRATION_V58;
use migrations_v59_v68::MIGRATION_V59;
use migrations_v59_v68::MIGRATION_V60;
use migrations_v59_v68::MIGRATION_V61;
use migrations_v59_v68::MIGRATION_V62;
use migrations_v59_v68::MIGRATION_V63;
use migrations_v59_v68::MIGRATION_V64;
use migrations_v59_v68::MIGRATION_V65;
use migrations_v59_v68::MIGRATION_V66;
use migrations_v59_v68::MIGRATION_V67;
use migrations_v59_v68::MIGRATION_V68;
use object_probes::column_exists;
use object_probes::index_exists;
use object_probes::table_exists;
use object_probes::trigger_exists;
use repairs::column_migration_already_applied;
#[cfg(test)]
use repairs::idempotent_creates;
use repairs::repair_recorded_migrations;
pub(crate) use runner::current_version;
pub use runner::migrate;

/// Current database schema version (== `MIGRATIONS.len()`).
pub const SCHEMA_VERSION: i64 = 68;

/// The oldest schema version whose binaries can safely use a database at
/// [`SCHEMA_VERSION`]. Before this existed every newer database locked out
/// every older binary, including for purely additive migrations (#293).
///
/// Migrations declared compatible (left at the previous minimum):
/// - v43: nullable machine-environment columns on `gate_results`. A v42
///   writer names its columns explicitly, so its rows simply leave them NULL.
/// - v44: nullable session short names; older binaries continue to ignore the
///   additional column.
/// - v45: three new tables for lifecycle telemetry. A writer that predates
///   them never names them, so they stay empty and every figure derived from
///   them is reported as unmeasured rather than as zero. Nothing existing is
///   renamed, retyped or given a new constraint, which is what would force
///   older binaries out.
/// - v46: one new table for named ownership claims. An older binary never
///   names it, so it neither sees nor writes claims.
/// - v47: keeps the existing `gate_results` columns, adds nullable clear
///   metadata, makes result ids AUTOINCREMENT, and seeds the sequence above
///   historical gate events. The minimum rises to v47 because an older
///   binary never reads `cleared_at`: it would keep serving a cleared failure
///   as a cached verdict and listing it as a blocker, and its `unblock` DELETE
///   is refused by the trigger below, so it could never clear it. The
///   migration fences already-open v46 writers with that DELETE trigger, and
///   records the new floor in the same transaction as the v47 schema marker.
/// - v48: five new tables for repository-wide pull request watches and their
///   deliveries (#606). An older binary never names them, so it neither polls
///   repository watches nor claims their deliveries; nothing existing changes.
/// - v49: adds nullable local operation provenance. A v48 writer names its
///   existing columns and can continue writing; a v48 reader safely ignores
///   the additional field.
/// - v50: adds a typed verification-candidate table. New writers keep the
///   legacy queue details in sync for older readers; the table is additive.
/// - v51: no schema change. It marks the first binaries that implement
///   `[collaboration] capture = "required"` (#660). Repositories that do not
///   require capture keep this minimum; one that does has its own floor
///   raised to [`COLLABORATION_FENCE_SCHEMA`] (see that constant).
/// - v52: adds the nullable gate execution-profile digest. Older readers
///   query only gate, tree and definition, so they could reuse a result
///   without checking its execution profile. The global floor therefore
///   rises to v52.
/// - v53: adds an optional per-session spawned-worktree instance witness.
///   Older readers and writers ignore the table. Missing witnesses never
///   authorize automatic removal, so v52 writers remain safe and the floor
///   stays at v52.
/// - v54: adds per-repository worktree-root binding records. Migration writes
///   only one unscoped `legacy_unbound` placeholder; existing databases retain
///   floor 52 until explicit binding. A fresh staged database raises its own
///   floor to 54 before publication. Bound rows are selected by a stable UUID
///   stored in the Git common directory; unbound rows may be scoped by that
///   directory without granting root authority. The table is excluded from
///   repair because recreating a missing row could erase identity evidence.
/// - v55: adds observational guarded-exec receipts. Older compatible writers
///   ignore the new table; it does not authorize cleanup or session changes,
///   so the global compatibility floor remains v52.
/// - v56 and v57: add observational tables. They do not authorize mutation,
///   so the floor remained v52.
/// - v58: no structural schema change. It fences writers that predate the
///   durable artifact-use producer protocol used by checkout reclamation.
///   Raising the floor prevents fresh old opens; already-open old database
///   handles are not revoked. Operators must drain those clients before
///   enabling unattended checkout or ignored-directory reclamation.
/// - v59: adds a transactional revision for cleanup-relevant session and
///   spawned-worktree witness changes, plus resumable cleanup-scan storage.
///   Its triggers ignore heartbeat-only updates, so active work does not
///   repeatedly invalidate a bounded history scan. Older v58 writers still
///   pass through the triggers, so the compatibility floor remains v58.
/// - v60: fences writers that predate the per-session operation lock and
///   renewable task-lease protocol. The floor blocks fresh old opens, but an
///   already-open v59 process is not revoked; operators must drain those
///   clients before enabling abandoned task-lease expiry.
/// - v61: one new table for automation notes (#1238). An older binary never
///   names it, so it neither shows nor acknowledges them; nothing existing
///   changes, so the floor stays v60.
/// - v62: one index for per-session event lookups. Older binaries maintain it
///   on write without naming it, so the floor stays v60.
/// - v63: a nullable `boot_id` on guarded-exec receipts. Older writers name
///   their columns and leave it NULL; a NULL boot id falls back to the
///   conservative timestamp rule, and older readers ignore the column, so the
///   floor stays v60.
/// - v64: a nullable `run_nonce` on coordinated operations, set when a run
///   starts and bound into its outcome journal. Older writers name their
///   columns and leave it NULL; a NULL nonce only means a journal can never
///   auto-settle that row (it keeps the manual reconcile path), and older
///   readers ignore the column, so the floor stays v60.
/// - v65: one index on `sessions (worktree_path)` covering cleaned rows too,
///   so `broker start` can skip a checkout path any session ever recorded.
///   Older binaries maintain it on write without naming it, so the floor
///   stays v60.
/// - v66: two new tables, `session_stacks` (explicit parent/child session
///   chaining) and `remote_branch_cleanup` (decisions of the merged remote
///   session-branch deletion lane). An older binary never names them: it
///   neither records stacks nor deletes remote branches, and nothing it reads
///   or writes changes, so the floor stays v60.
/// - v67 adds nullable session trace/JJ identity and defaulted synchronization
///   counters. Older binaries ignore them and continue writing their named
///   session columns, so the floor stays v60.
/// - v68 adds immutable broker audit rows and a durable JSONL sink outbox.
///   Older binaries ignore both tables, so the floor stays v60.
pub const MIN_COMPATIBLE_SCHEMA: i64 = 60;

/// Migration that introduced profile-bound gate-cache reads and writes.
const EXECUTION_PROFILE_CACHE_SCHEMA: i64 = 52;

/// Migration that fenced old writers from deleting cleared gate history.
/// Retain this floor while a database is partway through upgrading to v52.
const CLEARED_GATE_HISTORY_SCHEMA: i64 = 47;

/// The first binaries that publish a durable gate producer marker before
/// checkout probes, waits, and child dispatch. Old open connections are not
/// revoked by the floor; cleanup activation still requires an operator drain.
const ARTIFACT_USE_PROTOCOL_SCHEMA: i64 = 58;

/// The first binaries that coordinate session work with finite holder leases.
/// Keep expiry disabled by default and require an explicit old-client drain;
/// the schema floor cannot revoke already-open v59 handles.
const TASK_LEASE_PROTOCOL_SCHEMA: i64 = 60;

/// The first schema whose binaries implement required collaboration capture
/// (#660): the version of [`MIGRATION_V51`].
///
/// A repository whose effective config says `capture = "required"` has its
/// `meta.min_compatible_schema` raised to this value, so every older binary
/// refuses its database with [`BrokerError::SchemaTooNew`] instead of
/// submitting uncaptured work. The floor is never lowered, so turning required
/// off later does not let older binaries back in. If this migration is
/// renumbered on rebase, this constant must follow it; a test pins the pair.
pub const COLLABORATION_FENCE_SCHEMA: i64 = 51;

/// Why a database carries the collaboration fence (`meta.collaboration_fence`).
pub const COLLABORATION_FENCE_REASON: &str = "collaboration capture required";

pub const COLLABORATION_FENCE_UNRESOLVED_REASON: &str = "committed configuration unresolved";

/// Version stamped on every event row written by this binary.
pub const EVENTS_SCHEMA_VERSION: i64 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_compatibility_recheck_accepts_additive_schema_without_mutating_it() {
        let conn = migrated();
        require_live_schema_compatible(&conn).unwrap();
        let future = SCHEMA_VERSION + 1;
        conn.execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [future.to_string()],
        )
        .unwrap();
        require_live_schema_compatible(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), future);
        record_min_compatible_schema_floor(&conn, future).unwrap();
        assert!(
            matches!(require_live_schema_compatible(&conn), Err(BrokerError::SchemaTooNew { found, supported })
            if found == future && supported == SCHEMA_VERSION)
        );
        assert_eq!(current_version(&conn).unwrap(), future);
    }

    #[test]
    fn live_compatibility_recheck_refuses_missing_invalid_and_rewound_metadata() {
        for key in ["schema_version", "min_compatible_schema"] {
            for value in [None, Some("invalid"), Some("0"), Some("-1")] {
                let conn = migrated();
                if let Some(value) = value {
                    conn.execute("UPDATE meta SET value=?2 WHERE key=?1", [key, value])
                        .unwrap();
                } else {
                    conn.execute("DELETE FROM meta WHERE key=?1", [key])
                        .unwrap();
                }
                assert!(
                    matches!(
                        require_live_schema_compatible(&conn),
                        Err(BrokerError::InvalidSchemaMetadata(_))
                    ),
                    "{key} {value:?}"
                );
            }
        }
        let conn = migrated();
        conn.execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [(SCHEMA_VERSION - 1).to_string()],
        )
        .unwrap();
        assert!(matches!(
            require_live_schema_compatible(&conn),
            Err(BrokerError::InvalidSchemaMetadata(_))
        ));
    }

    fn migrated() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn
    }

    fn set_meta(conn: &Connection, key: &str, value: i64) {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn migration_rejects_damaged_metadata_before_writing() {
        for (key, value) in [
            ("schema_version", "broken"),
            ("schema_version", "-1"),
            ("schema_version", "0"),
            ("min_compatible_schema", "broken"),
            ("min_compatible_schema", "-1"),
            ("min_compatible_schema", "0"),
        ] {
            let conn = migrated();
            conn.execute("UPDATE meta SET value=?2 WHERE key=?1", [key, value])
                .unwrap();
            let before = conn.total_changes();
            assert!(
                matches!(migrate(&conn), Err(BrokerError::InvalidSchemaMetadata(_))),
                "{key}={value}"
            );
            assert_eq!(conn.total_changes(), before);
            assert!(conn.is_autocommit());
        }
        let conn = migrated();
        set_meta(&conn, "min_compatible_schema", SCHEMA_VERSION + 1);
        assert!(matches!(
            migrate(&conn),
            Err(BrokerError::SchemaTooNew { .. })
        ));
        conn.execute("DELETE FROM meta WHERE key='schema_version'", [])
            .unwrap();
        assert!(migrate(&conn).is_err());
    }

    #[test]
    fn failed_metadata_recheck_releases_the_migration_lock() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TRIGGER change_floor AFTER INSERT ON meta
             WHEN NEW.key='schema_version' AND NEW.value='1'
             BEGIN
                 INSERT INTO meta VALUES ('min_compatible_schema', 'broken');
             END;",
        )
        .unwrap();
        assert!(matches!(
            migrate(&conn),
            Err(BrokerError::InvalidSchemaMetadata(_))
        ));
        assert!(conn.is_autocommit());
        conn.execute("DELETE FROM meta WHERE key='min_compatible_schema'", [])
            .unwrap();
        assert_eq!(current_version(&conn).unwrap(), 1);
        migrate(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn failed_migration_commit_releases_the_lock_and_rolls_back_ddl() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER reject_commit AFTER INSERT ON meta
             WHEN NEW.key='schema_version'
             BEGIN
                 INSERT INTO child VALUES (1);
             END;",
        )
        .unwrap();
        assert!(migrate(&conn).is_err());
        assert!(conn.is_autocommit());
        assert!(!table_exists(&conn, "sessions").unwrap());
        assert_eq!(current_version(&conn).unwrap(), 0);
        conn.execute_batch("DROP TRIGGER reject_commit").unwrap();
        migrate(&conn).unwrap();
    }

    #[test]
    fn migration_bootstraps_empty_metadata_and_preserves_a_valid_higher_floor() {
        for version in [None, Some(0)] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
                .unwrap();
            if let Some(version) = version {
                set_meta(&conn, "schema_version", version);
            }
            migrate(&conn).unwrap();
            assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
            set_meta(&conn, "min_compatible_schema", SCHEMA_VERSION);
            migrate(&conn).unwrap();
            assert!(!schema_is_compatible_with(&conn, SCHEMA_VERSION, SCHEMA_VERSION - 1).unwrap());
        }
    }

    #[test]
    fn migrate_records_the_min_compatible_schema() {
        let conn = migrated();
        let value: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, MIN_COMPATIBLE_SCHEMA.to_string());
    }

    #[test]
    fn an_older_binary_opens_a_newer_database_only_when_declared_compatible() {
        // A newer binary applied an additive migration and kept the minimum.
        let conn = migrated();
        set_meta(&conn, "schema_version", SCHEMA_VERSION + 1);
        assert!(migrate(&conn).is_ok(), "additive newer schema must open");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION + 1);

        // A newer binary declared a breaking migration.
        set_meta(&conn, "min_compatible_schema", SCHEMA_VERSION + 1);
        assert!(matches!(
            migrate(&conn),
            Err(BrokerError::SchemaTooNew { .. })
        ));

        // A newer database from before the marker existed is refused.
        conn.execute("DELETE FROM meta WHERE key = 'min_compatible_schema'", [])
            .unwrap();
        assert!(matches!(
            migrate(&conn),
            Err(BrokerError::SchemaTooNew { .. })
        ));
    }

    /// The fence constant names migration v51, so a renumbering restack that
    /// moves the migration without the constant fails here.
    #[test]
    fn the_collaboration_fence_is_the_version_of_its_marker_migration() {
        let index = usize::try_from(COLLABORATION_FENCE_SCHEMA - 1).unwrap();
        assert_eq!(MIGRATIONS[index], MIGRATION_V51);
        const { assert!(SCHEMA_VERSION >= COLLABORATION_FENCE_SCHEMA) };
        const { assert!(MIN_COMPATIBLE_SCHEMA >= COLLABORATION_FENCE_SCHEMA) };
    }

    /// Without the fence a pre-#660 binary (schema 49) still opens a v51
    /// database; with it, that binary is refused and this one is not.
    #[test]
    fn the_collaboration_fence_refuses_older_binaries_and_is_never_lowered() {
        let conn = migrated_through(51);
        set_meta(&conn, "min_compatible_schema", CLEARED_GATE_HISTORY_SCHEMA);
        let found = current_version(&conn).unwrap();
        assert!(schema_is_compatible_with(&conn, found, 49).unwrap());
        assert_eq!(collaboration_fence(&conn).unwrap(), None);

        raise_collaboration_fence(&conn, "committed").unwrap();
        assert!(!schema_is_compatible_with(&conn, found, 49).unwrap());
        assert!(schema_is_compatible_with(&conn, found, COLLABORATION_FENCE_SCHEMA).unwrap());
        assert_eq!(
            collaboration_fence(&conn).unwrap(),
            Some(CollaborationFence {
                min_compatible_schema: COLLABORATION_FENCE_SCHEMA,
                reason: COLLABORATION_FENCE_REASON.into(),
                source: "committed".into(),
                state: "active",
            })
        );
        // Re-opening, re-raising and re-migrating never lower it.
        raise_collaboration_fence(&conn, "committed").unwrap();
        migrate(&conn).unwrap();
        record_min_compatible_schema(&conn).unwrap();
        assert!(!schema_is_compatible_with(&conn, found, 49).unwrap());

        // A higher floor from a later migration is kept.
        set_meta(
            &conn,
            "min_compatible_schema",
            COLLABORATION_FENCE_SCHEMA + 3,
        );
        raise_collaboration_fence(&conn, "committed").unwrap();
        assert_eq!(
            collaboration_fence(&conn)
                .unwrap()
                .unwrap()
                .min_compatible_schema,
            COLLABORATION_FENCE_SCHEMA + 3
        );
    }

    /// A raise that fails part-way rolls back and leaves no transaction open,
    /// so the connection keeps working and other processes are not blocked.
    #[test]
    fn a_failed_fence_raise_leaves_no_open_transaction() {
        let conn = migrated_through(51);
        set_meta(&conn, "min_compatible_schema", CLEARED_GATE_HISTORY_SCHEMA);
        conn.execute_batch(
            "CREATE TRIGGER refuse_fence_source BEFORE INSERT ON meta
             WHEN NEW.key = 'collaboration_fence_source'
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();
        assert!(raise_collaboration_fence(&conn, "committed").is_err());
        assert!(conn.is_autocommit(), "a transaction was left open");
        // The floor was rolled back with the rest.
        assert_eq!(collaboration_fence(&conn).unwrap(), None);
        let found = current_version(&conn).unwrap();
        assert!(schema_is_compatible_with(&conn, found, 49).unwrap());
        conn.execute_batch("BEGIN IMMEDIATE; COMMIT;").unwrap();
    }

    #[test]
    fn the_min_compatible_marker_is_never_lowered() {
        let conn = migrated();
        set_meta(&conn, "min_compatible_schema", MIN_COMPATIBLE_SCHEMA + 5);
        record_min_compatible_schema(&conn).unwrap();
        let value: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, (MIN_COMPATIBLE_SCHEMA + 5).to_string());
    }

    /// Apply migrations 1..=`through` the way `migrate` does, without the
    /// min-compatible bookkeeping, to build a database an older binary left.
    fn migrate_through(conn: &Connection, through: usize) {
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS.iter().take(through).enumerate() {
            conn.execute_batch(sql).unwrap();
            set_meta(conn, "schema_version", (index + 1) as i64);
        }
    }

    fn migrated_through(through: usize) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrate_through(&conn, through);
        conn
    }

    /// The exact insert a v42 binary (0.8.2-0.8.6) issues for a gate result: it
    /// names its columns and knows nothing of the v43 environment columns.
    const V42_GATE_RESULT_INSERT: &str = "INSERT INTO gate_results (gate_name, tree_hash,
             definition_hash, status, failure_class, exit_code, duration_ms, log_path,
             session_id, created_at, wait_duration_ms, first_output_ms, output_bytes)
         VALUES (?1, 'tree', 'def', 'pass', NULL, 0, 1200, NULL, NULL, ?2, 0, 5, 10)";

    #[test]
    fn v47_minimum_compatible_schema_is_committed_atomically() {
        let conn = migrated_through(46);
        set_meta(&conn, "min_compatible_schema", 42);
        conn.execute_batch(
            "CREATE TRIGGER refuse_min_compatible_raise
             BEFORE UPDATE OF value ON meta
             WHEN OLD.key = 'min_compatible_schema'
                  AND CAST(NEW.value AS INTEGER) > CAST(OLD.value AS INTEGER)
             BEGIN
                 SELECT RAISE(ABORT, 'injected compatibility-floor failure');
             END;",
        )
        .unwrap();

        assert!(
            migrate(&conn).is_err(),
            "the injected floor write must fail"
        );
        assert_eq!(current_version(&conn).unwrap(), 46);
        let minimum: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(minimum, "42");
        let columns = conn
            .prepare("PRAGMA table_info(gate_results)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(!columns.iter().any(|column| column == "cleared_at"));
    }

    #[test]
    fn an_already_open_v46_connection_cannot_delete_cleared_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broker.db");
        let old_connection = Connection::open(&path).unwrap();
        migrate_through(&old_connection, 46);
        old_connection
            .execute(V42_GATE_RESULT_INSERT, rusqlite::params!["old-failure", 1])
            .unwrap();
        old_connection
            .execute(
                "UPDATE gate_results SET status = 'fail', failure_class = 'test_failure'
                 WHERE id = 1",
                [],
            )
            .unwrap();

        let migrator = Connection::open(&path).unwrap();
        migrate(&migrator).unwrap();
        let deletion_before_clear =
            old_connection.execute("DELETE FROM gate_results WHERE id = 1", []);
        assert!(
            deletion_before_clear.is_err(),
            "a pre-migration writer must not erase an unmarked failure"
        );
        migrator
            .execute(
                "UPDATE gate_results SET cleared_at = 2, cleared_reason = 'operator review'
                 WHERE id = 1",
                [],
            )
            .unwrap();

        let deletion = old_connection.execute("DELETE FROM gate_results WHERE id = 1", []);
        assert!(
            deletion.is_err(),
            "a pre-migration writer must not erase a cleared result"
        );
        let reason: String = old_connection
            .query_row(
                "SELECT cleared_reason FROM gate_results WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(reason, "operator review");
    }

    #[test]
    fn v43_adds_nullable_gate_environment_columns_to_existing_rows() {
        let conn = migrated_through(42);
        conn.execute(V42_GATE_RESULT_INSERT, rusqlite::params!["before", 1])
            .unwrap();

        migrate(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        // The row written before the migration keeps its data and has no
        // environment: NULL, never a fabricated zero.
        let (duration, load_start, load_end, cpus, free): (
            i64,
            Option<f64>,
            Option<f64>,
            Option<i64>,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT duration_ms, load_avg_1m_start, load_avg_1m_end, cpu_count,
                        free_disk_bytes_start
                 FROM gate_results WHERE gate_name = 'before'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(duration, 1200);
        assert_eq!((load_start, load_end, cpus, free), (None, None, None, None));

        // A row written after it carries values.
        conn.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status,
                 created_at, load_avg_1m_start, load_avg_1m_end, cpu_count,
                 free_disk_bytes_start)
             VALUES ('after', 'tree', 'def', 'pass', 2, 12.5, 9.25, 10, 25000000000)",
            [],
        )
        .unwrap();
        let (load_start, load_end, cpus, free): (f64, f64, i64, i64) = conn
            .query_row(
                "SELECT load_avg_1m_start, load_avg_1m_end, cpu_count, free_disk_bytes_start
                 FROM gate_results WHERE gate_name = 'after'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (load_start, load_end, cpus, free),
            (12.5, 9.25, 10, 25_000_000_000)
        );
    }

    #[test]
    fn v47_preserves_gate_history_and_never_reuses_gate_result_ids() {
        let conn = migrated_through(46);
        conn.execute(
            "INSERT INTO gate_results (
                 id, gate_name, tree_hash, definition_hash, status, failure_class,
                 exit_code, duration_ms, created_at
             ) VALUES (
                 1506, 'unit', 'tree', 'definition', 'fail', 'test_failure', 1, 1200, 7
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gate_results (
                 id, gate_name, tree_hash, definition_hash, status, failure_class,
                 exit_code, duration_ms, created_at
             ) VALUES (
                 1507, 'unit', 'tree', 'definition', 'pass', NULL, 0, 10, 8
             )",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM gate_results WHERE id = 1507", [])
            .unwrap();
        conn.execute(
            "INSERT INTO events (id, schema_version, ts, kind, session_id, payload_json)
             VALUES (1507, ?1, 1507, 'gate.fail', NULL, '{}')",
            [EVENTS_SCHEMA_VERSION],
        )
        .unwrap();
        conn.execute("DELETE FROM events", []).unwrap();

        migrate(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let (gate, tree, status, failure_class, duration, cleared_at, cleared_reason): (
            String,
            String,
            String,
            Option<String>,
            i64,
            Option<i64>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT gate_name, tree_hash, status, failure_class, duration_ms,
                        cleared_at, cleared_reason
                 FROM gate_results WHERE id = 1506",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            (
                gate.as_str(),
                tree.as_str(),
                status.as_str(),
                failure_class.as_deref(),
                duration
            ),
            ("unit", "tree", "fail", Some("test_failure"), 1200)
        );
        assert_eq!((cleared_at, cleared_reason), (None, None));

        conn.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status, created_at)
             VALUES ('unit', 'tree', 'definition', 'pass', 8)",
            [],
        )
        .unwrap();
        let purged_id = conn.last_insert_rowid();
        assert!(
            purged_id > 1507,
            "pruned event ids still bound the gate-result high-water mark"
        );
        conn.execute("DELETE FROM gate_results WHERE id = ?1", [purged_id])
            .unwrap();
        conn.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status, created_at)
             VALUES ('unit', 'tree', 'definition', 'pass', 9)",
            [],
        )
        .unwrap();
        assert!(
            conn.last_insert_rowid() > purged_id,
            "a purged gate result id must never be reused"
        );
    }

    #[test]
    fn v54_additive_binding_schema_keeps_v52_reader_compatibility() {
        let conn = migrated_through(54);
        set_meta(&conn, "min_compatible_schema", 52);
        assert_eq!(current_version(&conn).unwrap(), 54);
        assert!(schema_is_compatible_with(&conn, 54, 52).unwrap());
        assert!(!schema_is_compatible_with(&conn, 54, 51).unwrap());
    }

    #[test]
    fn v57_helper_observations_preserve_existing_receipts_and_floor() {
        let conn = migrated_through(56);
        set_meta(&conn, "min_compatible_schema", 54);
        conn.execute_batch(
            "INSERT INTO sessions (
            id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at
        ) VALUES (1, '/synthetic', 'agent/synthetic', 'adopted', 'active', 1, 1, 1);
        INSERT INTO guarded_exec_receipts VALUES (
            '01234567890123456789012345678901', 1, 'running', 'unknown', NULL,
            'not_run', 'unknown', 1, 1);",
        )
        .unwrap();
        // Isolate the historical v57 change from later protocol floors.
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(MIGRATION_V57).unwrap();
        set_meta(&tx, "schema_version", 57);
        tx.commit().unwrap();
        assert_eq!(current_version(&conn).unwrap(), 57);
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "54"
        );
        assert!(table_exists(&conn, "guarded_exec_helper_observations").unwrap());
        assert!(schema_is_compatible_with(&conn, 56, 54).unwrap());
        assert!(!schema_is_compatible_with(&conn, 56, 53).unwrap());
        let phase: String = conn
            .query_row("SELECT phase FROM guarded_exec_receipts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(phase, "running");
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM guarded_exec_helper_observations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn v58_fences_old_writers_before_protocol_dependent_reclamation() {
        let conn = migrated_through(57);
        set_meta(&conn, "min_compatible_schema", 52);
        conn.execute_batch(MIGRATION_V58).unwrap();
        set_meta(&conn, "schema_version", 58);
        record_min_compatible_schema_floor(&conn, ARTIFACT_USE_PROTOCOL_SCHEMA).unwrap();
        assert_eq!(current_version(&conn).unwrap(), 58);
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "58"
        );
        assert!(schema_is_compatible_with(&conn, 58, 58).unwrap());
        assert!(!schema_is_compatible_with(&conn, 58, 57).unwrap());
        assert_eq!(MIGRATIONS[57], MIGRATION_V58);
    }

    #[test]
    fn v60_fences_old_writers_before_finite_task_expiry() {
        let conn = migrated_through(59);
        set_meta(&conn, "min_compatible_schema", 58);
        let before: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'automation_notes%' AND name <> 'events_by_session_kind' AND name <> 'sessions_by_worktree_path' AND name NOT LIKE 'session_stacks%' AND name NOT LIKE 'remote_branch_cleanup%' AND name NOT LIKE 'broker_events%' AND name NOT LIKE 'broker_event_sink_outbox%' AND name <> 'sessions_trace_id_insert'",
                [],
                |row| row.get(0),
            )
            .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(MIN_COMPATIBLE_SCHEMA, TASK_LEASE_PROTOCOL_SCHEMA);
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "60"
        );
        assert!(schema_is_compatible_with(&conn, 60, 60).unwrap());
        assert!(!schema_is_compatible_with(&conn, 60, 59).unwrap());
        assert_eq!(MIGRATIONS[59], MIGRATION_V60);
        let after: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'automation_notes%' AND name <> 'events_by_session_kind' AND name <> 'sessions_by_worktree_path' AND name NOT LIKE 'session_stacks%' AND name NOT LIKE 'remote_branch_cleanup%' AND name NOT LIKE 'broker_events%' AND name NOT LIKE 'broker_event_sink_outbox%' AND name <> 'sessions_trace_id_insert'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(before, after, "v60 is a protocol-only migration");
    }

    /// v61 only adds the automation notes table (#1238): a v60 binary
    /// stays compatible, and nothing it reads or writes changes.
    #[test]
    fn v61_automation_notes_keep_the_v60_compatibility_floor() {
        let conn = migrated_through(60);
        set_meta(&conn, "min_compatible_schema", 60);

        migrate(&conn).unwrap();

        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 61, 60).unwrap());
        assert_eq!(MIGRATIONS[60], MIGRATION_V61);
        conn.execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
             VALUES ('/w', 'b', 'adopted', 'active', 0, 0, 0)",
            [],
        )
        .unwrap();
        let session: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO automation_notes (sender, recipient_session_id, message, created_at)
             VALUES ('automation:x', ?1, 'm', 0)",
            [session],
        )
        .unwrap();
        let refused = conn.execute(
            "INSERT INTO automation_notes (sender, recipient_session_id, message, created_at)
             VALUES ('session:1', ?1, 'm', 0)",
            [session],
        );
        assert!(refused.is_err(), "a non-automation sender is refused");
    }

    #[test]
    fn v55_observational_exec_receipts_keep_the_v52_compatibility_floor() {
        let conn = migrated_through(55);
        set_meta(&conn, "min_compatible_schema", 52);
        assert_eq!(current_version(&conn).unwrap(), 55);
        assert!(table_exists(&conn, "guarded_exec_receipts").unwrap());
        assert!(schema_is_compatible_with(&conn, 55, 52).unwrap());
        assert!(!schema_is_compatible_with(&conn, 55, 51).unwrap());
        let floor: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(floor, "52");
    }

    #[test]
    fn explicit_binding_floor_fences_v53_writers() {
        let conn = migrated();
        set_meta(&conn, "min_compatible_schema", 54);
        assert!(!schema_is_compatible_with(&conn, SCHEMA_VERSION, 53).unwrap());
        assert!(schema_is_compatible_with(&conn, SCHEMA_VERSION, 54).unwrap());
    }

    #[test]
    fn v54_adds_legacy_unbound_state_without_raising_the_floor_or_repairing_identity() {
        let conn = migrated_through(53);
        set_meta(&conn, "min_compatible_schema", 52);
        assert!(table_exists(&conn, "spawned_worktree_instances").unwrap());

        conn.execute_batch(MIGRATION_V54).unwrap();
        set_meta(&conn, "schema_version", 54);
        assert!(table_exists(&conn, "spawned_worktree_instances").unwrap());

        let (state, floor): (String, String) = conn
            .query_row(
                "SELECT b.state, m.value
                 FROM repository_worktree_binding b
                 JOIN meta m ON m.key = 'min_compatible_schema'
                 WHERE b.binding_id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, "legacy_unbound");
        assert_eq!(floor, "52");

        conn.execute_batch("DROP TABLE repository_worktree_binding")
            .unwrap();
        repair_recorded_migrations(&conn).unwrap();
        assert!(!table_exists(&conn, "repository_worktree_binding").unwrap());
    }

    #[test]
    fn v48_only_adds_repository_watch_tables_and_keeps_v47_readers_compatible() {
        let before_conn = migrated_through(47);
        let schema = |conn: &Connection| -> Vec<(String, String)> {
            let mut statement = conn
                .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
                .unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = schema(&before_conn);
        let conn = migrated_through(48);
        // A v48 binary stamps the compatibility floor when it finishes
        // migrating; `migrated_through` stops before that step.
        set_meta(&conn, "min_compatible_schema", 47);
        assert_eq!(current_version(&conn).unwrap(), 48);
        let after = schema(&conn);
        for object in &before {
            assert!(after.contains(object), "v48 changed {}", object.0);
        }
        let added: Vec<&str> = after
            .iter()
            .filter(|object| !before.contains(object))
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            added,
            vec![
                "repository_delivery_outbox",
                "repository_delivery_outbox_due",
                "repository_delivery_subscriptions",
                "repository_watch_events",
                "repository_watch_pull_requests",
                "repository_watches",
                "repository_watches_due",
            ]
        );
        assert!(schema_is_compatible_with(&conn, 48, 47).unwrap());
    }

    #[test]
    fn v49_adds_agent_provenance_without_changing_its_historical_floor() {
        const { assert!(SCHEMA_VERSION >= 49) };
        let conn = migrated_through(48);
        set_meta(&conn, "min_compatible_schema", 47);
        conn.execute_batch(MIGRATION_V49).unwrap();
        set_meta(&conn, "schema_version", 49);
        assert_eq!(current_version(&conn).unwrap(), 49);
        assert!(schema_is_compatible_with(&conn, 49, 47).unwrap());
        assert!(!schema_is_compatible_with(&conn, 49, 46).unwrap());
        let floor: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(floor, "47", "v49 must preserve its historical floor");

        let from_v47 = migrated_through(49);
        set_meta(&from_v47, "min_compatible_schema", 47);
        assert_eq!(current_version(&from_v47).unwrap(), 49);
        assert!(schema_is_compatible_with(&from_v47, 49, 47).unwrap());

        let nullable: i64 = conn
            .query_row(
                r#"SELECT "notnull" FROM pragma_table_info('coordinated_operations')
                   WHERE name = 'agent_provenance_json'"#,
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(nullable, 0);
    }

    /// v51 changes nothing and retains the historical v47 floor until v52
    /// installs profile-bound cache semantics.
    #[test]
    fn v51_is_a_compatible_marker_that_leaves_the_floor_alone() {
        let conn = migrated_through(50);
        set_meta(&conn, "min_compatible_schema", 47);
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch(MIGRATION_V51).unwrap();
        set_meta(&conn, "schema_version", 51);
        assert_eq!(current_version(&conn).unwrap(), 51);
        let after: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        assert_eq!(after, tables, "v51 must not change the schema");
        assert!(schema_is_compatible_with(&conn, 51, 49).unwrap());
        assert!(schema_is_compatible_with(&conn, 51, 47).unwrap());
        assert_eq!(collaboration_fence(&conn).unwrap(), None);
    }

    #[test]
    fn v52_adds_nullable_gate_profiles_and_fences_older_cache_readers() {
        let conn = migrated_through(51);
        set_meta(&conn, "min_compatible_schema", 47);
        conn.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status, created_at)
             VALUES ('unit', 'tree', 'definition', 'pass', 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, SCHEMA_VERSION, 60).unwrap());
        assert!(!schema_is_compatible_with(&conn, SCHEMA_VERSION, 59).unwrap());

        let nullable: i64 = conn
            .query_row(
                r#"SELECT "notnull" FROM pragma_table_info('gate_results')
                   WHERE name = 'execution_profile_hash'"#,
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(nullable, 0);
        let legacy_profile: Option<String> = conn
            .query_row(
                "SELECT execution_profile_hash FROM gate_results WHERE gate_name = 'unit'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy_profile, None);
    }

    #[test]
    fn v52_upgrades_v47_and_v48_gate_history_with_the_profile_floor() {
        for from_version in [47, 48] {
            let conn = migrated_through(from_version);
            set_meta(&conn, "min_compatible_schema", 47);
            conn.execute(
                "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status, created_at)
                 VALUES ('legacy', 'tree', 'definition', 'pass', 1)",
                [],
            )
            .unwrap();

            migrate(&conn).unwrap();

            assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
            assert_eq!(
                conn.query_row(
                    "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
                "60"
            );
            assert!(schema_is_compatible_with(&conn, SCHEMA_VERSION, 60).unwrap());
            assert!(!schema_is_compatible_with(&conn, SCHEMA_VERSION, 59).unwrap());

            let nullable: i64 = conn
                .query_row(
                    r#"SELECT "notnull" FROM pragma_table_info('gate_results')
                       WHERE name = 'execution_profile_hash'"#,
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(nullable, 0);
            let profile: Option<String> = conn
                .query_row(
                    "SELECT execution_profile_hash FROM gate_results WHERE gate_name = 'legacy'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(profile, None, "v{from_version} history remains unprofiled");
        }
    }

    #[test]
    fn v52_raises_its_compatibility_floor_atomically_with_the_profile_column() {
        let conn = migrated_through(51);
        set_meta(&conn, "min_compatible_schema", 47);
        conn.execute_batch(
            "CREATE TRIGGER refuse_profile_floor_raise
             BEFORE UPDATE OF value ON meta
             WHEN OLD.key = 'min_compatible_schema'
                  AND CAST(NEW.value AS INTEGER) > CAST(OLD.value AS INTEGER)
             BEGIN
                 SELECT RAISE(ABORT, 'injected profile-floor failure');
             END;",
        )
        .unwrap();

        assert!(migrate(&conn).is_err());
        assert_eq!(current_version(&conn).unwrap(), 51);
        let minimum: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(minimum, "47");
        let columns = conn
            .prepare("PRAGMA table_info(gate_results)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            !columns
                .iter()
                .any(|column| column == "execution_profile_hash")
        );
    }

    #[test]
    fn v52_repairs_when_its_nullable_profile_column_was_added_before_the_marker() {
        let conn = migrated_through(51);
        conn.execute_batch("ALTER TABLE gate_results ADD COLUMN execution_profile_hash TEXT")
            .unwrap();
        set_meta(&conn, "min_compatible_schema", 47);

        migrate(&conn).unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(schema_is_compatible_with(&conn, SCHEMA_VERSION, 60).unwrap());
        let columns = conn
            .prepare("PRAGMA table_info(gate_results)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            columns
                .iter()
                .filter(|column| column.as_str() == "execution_profile_hash")
                .count(),
            1
        );
    }

    #[test]
    fn v53_adds_optional_spawn_witnesses_without_fencing_v52_writers() {
        let conn = migrated_through(53);
        set_meta(&conn, "min_compatible_schema", 52);
        assert_eq!(current_version(&conn).unwrap(), 53);
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "52"
        );
        assert!(schema_is_compatible_with(&conn, 53, 52).unwrap());
        assert!(!schema_is_compatible_with(&conn, 53, 51).unwrap());
        assert!(table_exists(&conn, "spawned_worktree_instances").unwrap());

        // A v52 writer does not know the additive table and can still create
        // ordinary session rows; such rows have no cleanup authority.
        conn.execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status,
                                   created_at, updated_at, last_activity_at)
             VALUES ('/legacy/worktree', 'agent/legacy', 'spawned', 'active', 1, 1, 1)",
            [],
        )
        .unwrap();
        let witness_count: i64 = conn
            .query_row(
                "SELECT count(*) FROM spawned_worktree_instances",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(witness_count, 0);

        conn.execute_batch("DROP TABLE spawned_worktree_instances")
            .unwrap();
        repair_recorded_migrations(&conn).unwrap();
        assert!(table_exists(&conn, "spawned_worktree_instances").unwrap());
    }

    #[test]
    fn v50_adds_and_repairs_the_typed_verification_candidate_table() {
        let conn = migrated_through(50);
        set_meta(&conn, "min_compatible_schema", 47);

        assert_eq!(current_version(&conn).unwrap(), 50);
        assert!(schema_is_compatible_with(&conn, 50, 47).unwrap());

        let columns = conn
            .prepare("SELECT name FROM pragma_table_info('verification_candidates') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            columns,
            vec![
                "queue_entry_id".to_string(),
                "base_commit".to_string(),
                "inputs_json".to_string(),
                "tree_id".to_string(),
                "commit_id".to_string()
            ]
        );

        conn.execute_batch("DROP TABLE verification_candidates")
            .unwrap();
        migrate(&conn).unwrap();
        assert!(table_exists(&conn, "verification_candidates").unwrap());
    }

    #[test]
    fn adopts_the_provisional_capture_marker_without_losing_its_floor() {
        // The provisional Local stack used v50 for the capture marker, so a
        // recorded version alone does not prove typed candidate objects exist.
        let conn = migrated_through(49);
        set_meta(&conn, "schema_version", 50);
        set_meta(&conn, "min_compatible_schema", 50);
        conn.execute(
            "INSERT INTO meta (key,value) VALUES ('collaboration_fence',?1)",
            [COLLABORATION_FENCE_REASON],
        )
        .unwrap();
        assert!(!table_exists(&conn, "verification_candidates").unwrap());
        migrate(&conn).unwrap();
        assert!(table_exists(&conn, "verification_candidates").unwrap());
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        let floor: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key='min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(floor, "60", "v60 requires task-lease-aware writers");
        raise_collaboration_fence(&conn, "committed").unwrap();
        assert_eq!(
            collaboration_fence(&conn)
                .unwrap()
                .unwrap()
                .min_compatible_schema,
            60
        );
        assert!(!schema_is_compatible_with(&conn, 51, 50).unwrap());
    }

    #[test]
    fn additive_v44_is_declared_compatible_for_a_v42_writer() {
        let conn = migrated_through(44);
        set_meta(&conn, "min_compatible_schema", 42);
        assert_eq!(current_version(&conn).unwrap(), 44);
        assert!(schema_is_compatible_with(&conn, 44, 42).unwrap());
        assert!(!schema_is_compatible_with(&conn, 44, 41).unwrap());

        conn.execute(V42_GATE_RESULT_INSERT, rusqlite::params!["old-writer", 3])
            .unwrap();
        let cpus: Option<i64> = conn
            .query_row(
                "SELECT cpu_count FROM gate_results WHERE gate_name = 'old-writer'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cpus, None);
    }

    #[test]
    fn additive_v45_is_declared_compatible_for_a_v42_writer() {
        let conn = migrated_through(45);
        set_meta(&conn, "min_compatible_schema", 42);
        assert_eq!(current_version(&conn).unwrap(), 45);
        assert!(schema_is_compatible_with(&conn, 45, 42).unwrap());
        assert!(!schema_is_compatible_with(&conn, 45, 41).unwrap());

        conn.execute(V42_GATE_RESULT_INSERT, rusqlite::params!["old-writer", 3])
            .unwrap();
        let cpus: Option<i64> = conn
            .query_row(
                "SELECT cpu_count FROM gate_results WHERE gate_name = 'old-writer'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cpus, None);
    }

    #[test]
    fn a_name_has_at_most_one_open_ownership_claim() {
        // The active binary is compatible with the migrated schema; a v46
        // binary is intentionally refused because its unblock deletes history.
        let conn = migrated();
        assert!(schema_is_compatible_with(&conn, 47, 47).unwrap());
        assert!(!schema_is_compatible_with(&conn, 47, 46).unwrap());
        for id in [1, 2] {
            conn.execute(
                "INSERT INTO sessions (
                     id, worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, '/repo/' || ?1, 'agent/x' || ?1, 'spawned', 'active', 1, 1, 1)",
                [id],
            )
            .unwrap();
        }
        let claim = |session: i64| {
            conn.execute(
                "INSERT INTO ownership_claims (name, session_id, purpose, claimed_at)
                 VALUES ('release v1', ?1, 'cut v1', 1)",
                [session],
            )
        };
        claim(1).unwrap();
        assert!(claim(2).is_err());
        conn.execute(
            "UPDATE ownership_claims SET released_at = 2 WHERE session_id = 1",
            [],
        )
        .unwrap();
        claim(2).unwrap();
    }

    #[test]
    fn a_session_has_at_most_one_open_activity_interval() {
        // The invariant the partial unique index exists to hold: concurrent
        // hook writes from every session in a repository must not open two
        // periods of attention for one session.
        let conn = migrated();
        conn.execute(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES (1, '/repo', 'agent/one', 'spawned', 'active', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_activity (session_id, started_at, last_signal_at)
             VALUES (1, 100, 100)",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO session_activity (session_id, started_at, last_signal_at)
                 VALUES (1, 200, 200)",
                [],
            )
            .is_err(),
            "a second open interval for the same session must be refused"
        );
        // A closed interval is history, not a conflict.
        conn.execute(
            "UPDATE session_activity SET ended_at = 150 WHERE session_id = 1",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_activity (session_id, started_at, last_signal_at)
             VALUES (1, 200, 200)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn a_pull_request_milestone_is_written_once_per_pull_request() {
        // First-seen facts are immutable, so the key is the pull request
        // itself: a second observer of the same pull request updates the
        // existing row's facts rather than adding a competing one.
        let conn = migrated();
        conn.execute(
            "INSERT INTO pull_request_milestones (repository, pr_number, opened_at, first_seen_at, updated_at)
             VALUES ('o/r', 7, 1000, 1000, 1000)",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO pull_request_milestones (repository, pr_number, opened_at, first_seen_at, updated_at)
                 VALUES ('o/r', 7, 2000, 2000, 2000)",
                [],
            )
            .is_err(),
            "a pull request must have one milestone row"
        );
    }

    #[test]
    fn a_pull_request_links_to_several_sessions() {
        // Two sessions can each open a watch on one pull request — a session
        // that created it and one that was later assigned its review — so the
        // link table is many-to-many and the primary key allows it. Without
        // that, the second link is silently dropped and the pull request looks
        // like it belongs to whoever saw it first.
        let conn = migrated();
        for (id, path) in [(1i64, "/one"), (2, "/two")] {
            conn.execute(
                "INSERT INTO sessions (
                     id, worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, ?2, 'agent/x', 'spawned', 'active', 1, 1, 1)",
                rusqlite::params![id, path],
            )
            .unwrap();
        }
        for session in [1i64, 2] {
            conn.execute(
                "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at)
                 VALUES ('o/r', 7, ?1, 10)",
                rusqlite::params![session],
            )
            .unwrap();
        }
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pull_request_session_links WHERE repository='o/r' AND pr_number=7",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn v40_preserves_gate_results_and_accepts_build_failure() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS.iter().take(39).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO gate_results (
                 id, gate_name, tree_hash, status, exit_code, duration_ms,
                 log_path, session_id, created_at, failure_class,
                 definition_hash, wait_duration_ms, first_output_ms, output_bytes
             ) VALUES (
                 7, 'cargo-test', 'e833c8c3', 'fail', 101, 24281,
                 '/logs/cargo-test.log', NULL, 1700, 'test_failure',
                 'definition', 76, NULL, 1185
             )",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "UPDATE gate_results SET failure_class = 'build_failure' WHERE id = 7",
                [],
            )
            .is_err(),
            "the old CHECK is what forces the rebuild"
        );

        conn.execute_batch(MIGRATIONS[39]).unwrap();

        let row: (String, String, i64, String, i64) = conn
            .query_row(
                "SELECT gate_name, status, exit_code, failure_class, output_bytes
                 FROM gate_results WHERE id = 7",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "cargo-test".to_string(),
                "fail".to_string(),
                101,
                "test_failure".to_string(),
                1185
            ),
            "the copy must carry every column and reclassify nothing"
        );

        let indexes: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master
                 WHERE type = 'index' AND tbl_name = 'gate_results' AND name IN (
                     'gate_results_by_gate_tree',
                     'gate_results_by_gate_tree_definition',
                     'gate_results_by_retention_age'
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            indexes, 3,
            "the rebuild must restore every index it dropped"
        );

        conn.execute(
            "UPDATE gate_results SET failure_class = 'build_failure' WHERE id = 7",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "UPDATE gate_results SET failure_class = 'not_a_class' WHERE id = 7",
                [],
            )
            .is_err(),
            "widening the CHECK must not stop it rejecting unknown values"
        );
    }

    #[test]
    fn v42_adds_session_scopes_without_disturbing_existing_sessions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS.iter().take(41).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                worktree_path, branch, origin, status, task, diff_base,
                created_at, updated_at, last_activity_at
             ) VALUES ('/repo/worktree', 'agent/legacy', 'adopted', 'active',
                       'legacy task', 'base', 1, 1, 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        // The session that predates the migration is untouched.
        let task: String = conn
            .query_row("SELECT task FROM sessions WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(task, "legacy task");

        // A target can be recorded against it.
        conn.execute(
            "INSERT INTO session_scopes
                 (session_id, kind, value, operation, source, created_at)
             VALUES (1, 'symbol', 'PaymentService', 'replace', 'declared', 1)",
            [],
        )
        .unwrap();

        // One row per (session, kind, value): re-recording a target updates it
        // rather than accumulating duplicates that would pair with themselves.
        conn.execute(
            "INSERT INTO session_scopes
                 (session_id, kind, value, operation, source, created_at)
             VALUES (1, 'symbol', 'PaymentService', 'extend', 'derived', 2)
             ON CONFLICT (session_id, kind, value) DO UPDATE SET
                 operation = excluded.operation",
            [],
        )
        .unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM session_scopes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1, "the target must not be recorded twice");

        // The stored strings are the contract: an operation outside the
        // vocabulary is refused rather than silently kept.
        let refused = conn.execute(
            "INSERT INTO session_scopes
                 (session_id, kind, value, operation, source, created_at)
             VALUES (1, 'symbol', 'Other', 'rewrite', 'declared', 3)",
            [],
        );
        assert!(refused.is_err(), "unknown operation must be refused");

        let refused_kind = conn.execute(
            "INSERT INTO session_scopes
                 (session_id, kind, value, operation, source, created_at)
             VALUES (1, 'ledger', 'Other', 'extend', 'declared', 3)",
            [],
        );
        assert!(refused_kind.is_err(), "unknown kind must be refused");
    }

    #[test]
    fn v41_adds_session_context_columns_without_changing_existing_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS.iter().take(40).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                worktree_path, branch, origin, status, task, diff_base,
                created_at, updated_at, last_activity_at
             ) VALUES ('/repo/worktree', 'agent/legacy', 'adopted', 'active',
                       'legacy task', 'base', 1, 1, 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(sessions)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in ["repository_name", "tab_name", "ai_provider", "short_name"] {
            assert!(
                columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        let context: (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT repository_name, tab_name, ai_provider, short_name
                 FROM sessions WHERE branch = 'agent/legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(context, (None, None, None, None));
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v30_preserves_advisories_and_accepts_explicit_suppression() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS.iter().take(29).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO advisories (
                 identity, audience, producer, session_id, severity,
                 queue_entry_id, integration_sha, paths_json, evidence_json,
                 created_at, resolution_state
             ) VALUES (
                 'history:test', 'maintainer', 'conflict_history', NULL,
                 'warning', NULL, NULL, '[]', '[]', 1, 'acknowledged'
             )",
            [],
        )
        .unwrap();
        let advisory_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO advisory_delivery_metrics (
                 advisory_id, surface, first_shown_at, last_shown_at,
                 show_count, acted_at, action
             ) VALUES (?1, 'inventory', 1, 1, 1, 1, 'acknowledged')",
            [advisory_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO external_coordination_events (
                 provider, provider_event_id, event_type, repository,
                 target_branch, pr_number, commit_sha, occurred_at,
                 verification_method, verified_at, normalized_digest,
                 status, advisory_id, received_at
             ) VALUES (
                 'github', 'event-1', 'review', 'owner/repo', 'main', 1,
                 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1,
                 'authenticated_poll', 1, 'digest', 'advisory_created', ?1, 1
             )",
            [advisory_id],
        )
        .unwrap();
        migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT audience || ':' || producer || ':' || resolution_state
                 FROM advisories WHERE identity = 'history:test'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "maintainer:conflict_history:acknowledged"
        );
        conn.execute(
            "UPDATE advisories SET suppressed_at = 2
             WHERE identity = 'history:test'",
            [],
        )
        .unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT resolution_state || ':' || suppressed_at
                 FROM advisories WHERE identity = 'history:test'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "acknowledged:2"
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM external_coordination_events
                 WHERE advisory_id = ?1",
                [advisory_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v15_adds_newest_first_operation_history_indexes() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let mut statement = conn
            .prepare("PRAGMA index_list('coordinated_operations')")
            .unwrap();
        let indexes = statement
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "coordinated_operations_history_by_id",
            "coordinated_operations_history_by_session",
            "coordinated_operations_history_by_status",
            "coordinated_operations_history_by_repository",
            "coordinated_operations_history_by_provider",
        ] {
            assert!(indexes.iter().any(|index| index == expected), "{expected}");
        }
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v17_adds_entry_exposures_and_preserves_v16_advisories() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..16].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO advisories (
                 identity, severity, paths_json, evidence_json, created_at,
                 resolution_state, acknowledged_at
             ) VALUES ('legacy-advisory', 'warning', '[]', '[]', 1,
                       'acknowledged', 2)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(advisories)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "identity",
            "session_id",
            "severity",
            "queue_entry_id",
            "integration_sha",
            "paths_json",
            "evidence_json",
            "created_at",
            "resolution_state",
            "acknowledged_at",
            "resolved_at",
            "resolution_evidence",
        ] {
            assert!(
                columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        let exposure_columns = conn
            .prepare("PRAGMA table_info(entry_path_exposures)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "queue_entry_id",
            "promotion_sha",
            "paths_json",
            "state",
            "resolved_at",
            "resolution_kind",
            "resolution_sha",
            "resolution_evidence",
        ] {
            assert!(
                exposure_columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        let preserved = conn
            .query_row(
                "SELECT resolution_state, acknowledged_at, resolved_at
                 FROM advisories WHERE identity = 'legacy-advisory'",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(preserved, ("acknowledged".into(), Some(2), None));
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v9_preserves_the_original_baseline_for_live_pre_contract_sessions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..8].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                worktree_path, branch, origin, status, task, diff_base,
                created_at, updated_at, last_activity_at
             ) VALUES ('/repo/worktree', 'agent/live', 'adopted', 'active',
                       'task', 'original-sha', 1, 1, 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let row = conn
            .query_row(
                "SELECT adoption_base, deployment_state_digest,
                        repository_contract_backfilled
                 FROM sessions WHERE branch = 'agent/live'",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0.as_deref(), Some("original-sha"));
        assert_eq!(
            row.1, None,
            "filesystem-dependent backfill runs in Broker::open"
        );
        assert!(!row.2);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v10_marks_existing_operation_identity_as_legacy_unverified() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..9].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                worktree_path, branch, origin, status, created_at, updated_at,
                last_activity_at
             ) VALUES ('/repo', 'agent/legacy', 'adopted', 'cleaned', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO coordinated_operations (
                session_id, provider, repository, scope, effect, status,
                command_json, pid, created_at, updated_at
             ) VALUES (1, 'git', 'GitHub.com/Owner/Repo', 'repository', 'write',
                       'succeeded', '[]', 1, 1, 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let row: (Option<String>, String) = conn
            .query_row(
                "SELECT host_operation_id, identity_provenance
                 FROM coordinated_operations WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row.0, None);
        assert_eq!(row.1, "legacy_unverified_identity");
    }

    #[test]
    fn v11_preserves_adoption_provenance_without_inventing_acceptance() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..10].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                worktree_path, branch, origin, status, diff_base, adoption_base,
                created_at, updated_at, last_activity_at
             ) VALUES ('/repo', 'agent/legacy', 'adopted', 'active',
                       'refreshed-diff-base', 'original-adopted-head', 1, 2, 2)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let row = conn
            .query_row(
                "SELECT adopted_head, accepted_session_head,
                        accepted_integration_commit, accepted_integration_tree,
                        accepted_queue_entry_id, accepted_at
                 FROM sessions WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0.as_deref(), Some("original-adopted-head"));
        assert_eq!(
            (row.1, row.2, row.3, row.4, row.5),
            (None, None, None, None, None)
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);

        let err = conn
            .execute(
                "UPDATE sessions SET adopted_head = 'rewritten' WHERE id = 1",
                [],
            )
            .unwrap_err();
        assert!(err.to_string().contains("adopted_head is immutable"));
    }

    #[test]
    fn v18_adds_recipient_indexed_session_notes_without_rewriting_history() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..17].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }

        migrate(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(session_notes)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            columns,
            [
                "id",
                "sender_session_id",
                "recipient_session_id",
                "message",
                "created_at",
                "acknowledged_at",
            ]
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v19_separates_logical_closure_from_physical_cleanup() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..18].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES (1, '/tmp/retained', 'agent/retained', 'spawned', 'cleaned', 10, 20, 10)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES (2, '/tmp/live', 'agent/live', 'spawned', 'active', 10, 20, 10)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let retained: (String, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT cleanup_state, closed_at, cleanup_completed_at FROM sessions WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(retained, ("closed".into(), Some(20), None));
        let live: (String, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT cleanup_state, closed_at, cleanup_completed_at FROM sessions WHERE id = 2",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(live, ("open".into(), None, None));
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v62_finds_a_sessions_latest_event_through_an_index_and_keeps_the_floor() {
        let conn = migrated_through(61);
        set_meta(&conn, "min_compatible_schema", 60);

        migrate(&conn).unwrap();

        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 62, 60).unwrap());
        for query in [
            "SELECT id FROM events WHERE session_id = 1 AND kind = 'k' ORDER BY id DESC LIMIT 1",
            "SELECT id, ts, payload_json FROM events
             WHERE session_id = 1 AND kind IN ('a', 'b') ORDER BY id DESC LIMIT 1",
        ] {
            let plan: String = conn
                .query_row(&format!("EXPLAIN QUERY PLAN {query}"), [], |row| row.get(3))
                .unwrap();
            assert!(plan.contains("events_by_session_kind"), "{query}: {plan}");
        }
    }

    #[test]
    fn v63_adds_a_nullable_receipt_boot_id_and_keeps_the_floor() {
        let conn = migrated_through(62);
        set_meta(&conn, "min_compatible_schema", 60);
        conn.execute_batch(
            "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at)
             VALUES (1, '/w', 'agent/w', 'adopted', 'active', 1, 1, 1);
             INSERT INTO guarded_exec_receipts (receipt_id, session_id, phase,
                 command_outcome, ownership_audit, process_group_cleanup,
                 created_at_ms, updated_at_ms)
             VALUES ('0123456789abcdef0123456789abcdef', 1, 'running',
                 'unknown', 'not_run', 'unknown', 1, 1);",
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 63, 60).unwrap());
        let boot_id: Option<String> = conn
            .query_row("SELECT boot_id FROM guarded_exec_receipts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(boot_id, None, "an older writer's receipt keeps NULL");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v64_adds_a_nullable_operation_run_nonce_and_keeps_the_floor() {
        let conn = migrated_through(63);
        set_meta(&conn, "min_compatible_schema", 60);
        conn.execute_batch(
            "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at)
             VALUES (1, '/w', 'agent/w', 'adopted', 'active', 1, 1, 1);
             INSERT INTO coordinated_operations (session_id, provider, repository,
                 scope, effect, status, command_json, pid, created_at, updated_at)
             VALUES (1, 'git', 'local:/w', 'repository', 'write', 'running',
                 '[\"git\",\"branch\",\"x\"]', 1, 1, 1);",
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 64, 60).unwrap());
        let nonce: Option<String> = conn
            .query_row("SELECT run_nonce FROM coordinated_operations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(nonce, None, "an older binary's run keeps NULL");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v65_indexes_every_session_path_and_keeps_the_floor() {
        let conn = migrated_through(64);
        set_meta(&conn, "min_compatible_schema", 60);

        migrate(&conn).unwrap();

        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 65, 60).unwrap());
        assert_eq!(MIGRATIONS[64], MIGRATION_V65);
        let plan: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT 1 FROM sessions WHERE worktree_path = '/w' LIMIT 1",
                [],
                |row| row.get(3),
            )
            .unwrap();
        assert!(plan.contains("sessions_by_worktree_path"), "{plan}");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// v66 only adds the stacking and remote-branch cleanup tables: a v65
    /// binary stays compatible, and a repeated open re-creates nothing.
    #[test]
    fn v66_stack_and_remote_branch_tables_keep_the_v60_floor() {
        let conn = migrated_through(65);
        set_meta(&conn, "min_compatible_schema", 60);

        migrate(&conn).unwrap();

        assert_eq!(MIN_COMPATIBLE_SCHEMA, 60);
        assert!(schema_is_compatible_with(&conn, 66, 60).unwrap());
        assert_eq!(MIGRATIONS[65], MIGRATION_V66);
        assert!(table_exists(&conn, "session_stacks").unwrap());
        assert!(table_exists(&conn, "remote_branch_cleanup").unwrap());
        conn.execute(
            "INSERT INTO session_stacks (session_id, parent_session_id, parent_branch,
                 parent_tip, base_branch, created_at, updated_at)
             VALUES (2, 1, 'agent/a', 'abc', 'agent/a', 0, 0)",
            [],
        )
        .unwrap();
        let refused = conn.execute(
            "INSERT INTO session_stacks (session_id, parent_session_id, parent_branch,
                 parent_tip, base_branch, parent_state, created_at, updated_at)
             VALUES (3, 1, 'agent/a', 'abc', 'agent/a', 'gone', 0, 0)",
            [],
        );
        assert!(refused.is_err(), "an unknown parent state is refused");
        let refused = conn.execute(
            "INSERT INTO remote_branch_cleanup (session_id, branch, outcome, reason, decided_at)
             VALUES (1, 'agent/a', 'maybe', 'r', 0)",
            [],
        );
        assert!(refused.is_err(), "an unknown outcome is refused");
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v20_indexes_every_retention_age_walk() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        for (table, expected) in [
            ("events", "events_by_retention_age"),
            ("gate_results", "gate_results_by_retention_age"),
            ("merge_queue", "merge_queue_by_retention_status_age"),
            ("sessions", "sessions_by_cleanup_age"),
        ] {
            let mut statement = conn
                .prepare(&format!("PRAGMA index_list('{table}')"))
                .unwrap();
            let indexes = statement
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert!(indexes.iter().any(|index| index == expected), "{table}");
        }
    }

    #[test]
    fn v21_indexes_latest_queue_entry_by_session() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let indexes = conn
            .prepare("PRAGMA index_list('merge_queue')")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            indexes
                .iter()
                .any(|index| index == "merge_queue_by_session_id")
        );
    }

    #[test]
    fn v22_adds_bounded_advisory_delivery_metrics() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'advisory_delivery_metrics'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains("PRIMARY KEY (advisory_id, surface)"));
        let columns = conn
            .prepare("PRAGMA table_info(advisory_delivery_metrics)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            columns,
            [
                "advisory_id",
                "session_id",
                "surface",
                "first_shown_at",
                "last_shown_at",
                "show_count",
                "acted_at",
                "action",
            ]
        );
    }

    #[test]
    fn v23_adds_redacted_external_event_storage_without_rewriting_history() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..22].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO events (schema_version, ts, kind) VALUES (1, 10, 'legacy')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(external_coordination_events)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "provider_event_id",
            "normalized_digest",
            "status",
            "session_id",
            "advisory_id",
            "reconciliation_reason_digest",
        ] {
            assert!(
                columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        for forbidden in ["payload", "body", "comment", "diff", "credential", "task"] {
            assert!(
                columns.iter().all(|column| !column.contains(forbidden)),
                "forbidden storage column {forbidden}"
            );
        }
        assert_eq!(
            conn.query_row("SELECT kind FROM events WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "legacy"
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v24_adds_review_provenance_and_transition_history() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..23].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }

        migrate(&conn).unwrap();

        let lifecycle_columns = conn
            .prepare("PRAGMA table_info(review_lifecycles)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "session_id",
            "queue_entry_id",
            "repository",
            "target_branch",
            "pr_number",
            "commit_sha",
            "state",
            "generation",
            "evidence_digest",
            "unlock_operation_id",
        ] {
            assert!(lifecycle_columns.iter().any(|column| column == expected));
        }
        let transition_columns = conn
            .prepare("PRAGMA table_info(review_lifecycle_transitions)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in ["from_state", "to_state", "commit_sha", "operation_id"] {
            assert!(transition_columns.iter().any(|column| column == expected));
        }
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v25_preserves_review_history_and_makes_only_active_owners_unique() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..24].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES (1, '/tmp/old', 'agent/old', 'spawned', 'cleaned', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_lifecycles (
                 session_id, repository, target_branch, pr_number, commit_sha,
                 state, generation, created_at, updated_at
             ) VALUES (1, 'github.com/acme/product', 'main', 42,
                       'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                       'review_requested', 3, 1, 1)",
            [],
        )
        .unwrap();
        let lifecycle_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO review_lifecycle_transitions (
                 lifecycle_id, from_state, to_state, commit_sha, created_at
             ) VALUES (?1, 'local_submission_verified', 'review_requested',
                       'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1)",
            [lifecycle_id],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(
            conn.query_row(
                "SELECT active, generation FROM review_lifecycles WHERE id = ?1",
                [lifecycle_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap(),
            (1, 3)
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM review_lifecycle_transitions WHERE lifecycle_id = ?1",
                [lifecycle_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        let indexes = conn
            .prepare("PRAGMA index_list('review_lifecycles')")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            indexes
                .iter()
                .any(|name| name == "review_lifecycles_active_session")
        );
        assert!(
            indexes
                .iter()
                .any(|name| name == "review_lifecycles_active_pr")
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v29_types_legacy_advisories_as_session_coordination() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..28].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO advisories (
                 identity, severity, paths_json, evidence_json, created_at,
                 resolution_state
             ) VALUES ('legacy', 'warning', '[]', '[]', 1, 'outstanding')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(
            conn.query_row(
                "SELECT audience, producer FROM advisories WHERE identity = 'legacy'",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap(),
            ("session".into(), "coordination".into())
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// The unique index is the whole point of the table: it is what turns
    /// "the scheduler already decided not to ask again" into a fact the
    /// database enforces across a crash. Without it a re-run of the executor
    /// spawns a second reviewer on the same head.
    #[test]
    fn v33_makes_one_review_per_head_a_database_fact() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let now = 1_700_000_000_000_i64;
        let insert = "INSERT INTO review_requests
             (repository, pr_number, review_type, head_commit, backend, state,
              requested_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'requested', ?6, ?6)";
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "security", "abc", "chau7", now],
        )
        .unwrap();
        let duplicate = conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "security", "abc", "chau7", now],
        );
        assert!(
            duplicate.is_err(),
            "a second request for the same head must be refused"
        );

        // A new head is a new review, and a different dimension on the same
        // head is too -- the index constrains the pair, not the pull request.
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "security", "def", "chau7", now],
        )
        .unwrap();
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "performance", "abc", "codex", now],
        )
        .unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// v37 widens the state CHECK, which SQLite can only do by rebuilding the
    /// table. A rebuild is where a column added by an `ALTER` quietly goes
    /// missing, and v36's `base_commit` is exactly such a column -- losing it
    /// would silently turn every `head_and_base` dimension back into `head`.
    #[test]
    fn v37_admits_a_waived_review_and_carries_the_recorded_base() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..36].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        let now = 1_700_000_000_000_i64;
        let insert = "INSERT INTO review_requests
             (repository, pr_number, review_type, head_commit, base_commit,
              backend, state, detail, requested_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)";
        conn.execute(
            insert,
            rusqlite::params![
                "o/r",
                7,
                "code",
                "abc",
                "base111",
                "chau7",
                "satisfied",
                "shipped",
                now
            ],
        )
        .unwrap();
        // A row with no recorded base, which is every row written before v36.
        conn.execute(
            insert,
            rusqlite::params![
                "o/r",
                7,
                "security",
                "abc",
                None::<String>,
                "chau7",
                "requested",
                None::<String>,
                now
            ],
        )
        .unwrap();

        // `waived` must be impossible before the migration, or this test would
        // pass without v37 doing anything at all.
        assert!(
            conn.execute(
                insert,
                rusqlite::params![
                    "o/r",
                    7,
                    "docs",
                    "abc",
                    None::<String>,
                    "waiver",
                    "waived",
                    "d",
                    now
                ],
            )
            .is_err(),
            "v36 must reject `waived`, otherwise v37 is a no-op"
        );

        migrate(&conn).unwrap();

        let (base, detail): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT base_commit, detail FROM review_requests WHERE review_type = 'code'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            base.as_deref(),
            Some("base111"),
            "the rebuild must carry v36's base_commit or freshness silently regresses"
        );
        assert_eq!(detail.as_deref(), Some("shipped"));
        let missing: Option<String> = conn
            .query_row(
                "SELECT base_commit FROM review_requests WHERE review_type = 'security'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            missing, None,
            "and must not invent one for a row that had none"
        );

        conn.execute(
            insert,
            rusqlite::params![
                "o/r",
                7,
                "docs",
                "abc",
                None::<String>,
                "waiver",
                "waived",
                "d",
                now
            ],
        )
        .expect("v37 admits the waived state");

        assert!(
            conn.execute(
                insert,
                rusqlite::params![
                    "o/r",
                    7,
                    "perf",
                    "abc",
                    None::<String>,
                    "chau7",
                    "pending",
                    None::<String>,
                    now
                ],
            )
            .is_err(),
            "the state CHECK must survive the rebuild"
        );
        assert!(
            conn.execute(
                insert,
                rusqlite::params![
                    "o/r",
                    7,
                    "docs",
                    "abc",
                    None::<String>,
                    "waiver",
                    "waived",
                    "d",
                    now
                ],
            )
            .is_err(),
            "the one-review-per-head index must survive the rebuild"
        );
    }

    /// v38 makes request and completion provenance independent. Existing rows
    /// are request facts from the old schema, so their request head is copied
    /// explicitly while completion facts remain unknown rather than inferred.
    #[test]
    fn v38_adds_typed_completion_facts_and_allows_unsolicited_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..37].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO review_requests
             (repository, pr_number, review_type, head_commit, base_commit,
              backend, state, detail, requested_at, updated_at)
             VALUES ('o/r', 7, 'security', 'requested', NULL, 'chau7',
                     'requested', NULL, 100, 100)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(review_requests)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in [
            "requested_for_commit",
            "trigger",
            "completed_at",
            "completed_for_commit",
            "verdict",
            "reviewer_provider",
            "reviewer_model",
        ] {
            assert!(
                columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        let old: (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT requested_for_commit, completed_for_commit, verdict
                 FROM review_requests WHERE review_type = 'security'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(old, (Some("requested".into()), None, None));

        conn.execute(
            "INSERT INTO review_requests (
                 repository, pr_number, review_type, head_commit,
                 trigger, backend, state, requested_at, completed_at,
                 completed_for_commit, verdict, reviewer_provider,
                 reviewer_model, updated_at
             ) VALUES ('o/r', 7, 'code', 'completed', 'unsolicited',
                       'unsolicited', 'satisfied', NULL, 200, 'completed',
                       'pass', 'github', 'reviewer-model', 200)",
            [],
        )
        .unwrap();
        let unsolicited: (Option<i64>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT requested_at, trigger, completed_for_commit
                 FROM review_requests WHERE review_type = 'code'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            unsolicited,
            (None, Some("unsolicited".into()), Some("completed".into()))
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn v39_adds_releasable_checkpoint_pins_and_expired_exposures() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..38].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, created_at, updated_at,
                 last_activity_at
             ) VALUES (1, '/tmp/worktree', 'branch', 'adopted', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO merge_queue (
                 id, session_id, head_commit, base_commit, status, created_at, updated_at
             ) VALUES (1, 1, 'head', 'base', 'promoted', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO entry_path_exposures (
                 queue_entry_id, promotion_sha, paths_json, created_at, state
             ) VALUES (1, 'promotion', '[\"src/lib.rs\"]', 1, 'outstanding')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let preserved: (String, String) = conn
            .query_row(
                "SELECT promotion_sha, state
                 FROM entry_path_exposures WHERE queue_entry_id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(preserved, ("promotion".into(), "outstanding".into()));
        conn.execute(
            "INSERT INTO gc_checkpoint_pin_releases
                 (session_id, queue_entry_id, released_at)
             VALUES (1, 1, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE entry_path_exposures
             SET state = 'expired', resolved_at = 2,
                 resolution_kind = 'expired'
             WHERE queue_entry_id = 1",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "UPDATE entry_path_exposures
                 SET state = 'unknown' WHERE queue_entry_id = 1",
                [],
            )
            .is_err()
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// v33 spelled two different outcomes `abandoned`: a review the policy
    /// deliberately performs nothing for, and a review nobody managed to ask
    /// for. Only the second may be asked for again, so the ledger could not
    /// answer its own question without also reading `backend`. v34 gives the
    /// first its own name and leaves `abandoned` meaning exactly one thing.
    #[test]
    fn v34_separates_a_settled_record_from_a_review_nobody_was_asked_for() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..33].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }
        let now = 1_700_000_000_000_i64;
        let insert = "INSERT INTO review_requests
             (repository, pr_number, review_type, head_commit, backend, state,
              requested_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)";
        // The two v33 rows that need telling apart, plus one that must not move.
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "docs", "abc", "record", "abandoned", now],
        )
        .unwrap();
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "security", "abc", "chau7", "abandoned", now],
        )
        .unwrap();
        conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "code", "abc", "chau7", "satisfied", now],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let state = |review_type: &str| -> String {
            conn.query_row(
                "SELECT state FROM review_requests WHERE review_type = ?1",
                [review_type],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            state("docs"),
            "recorded",
            "a record-only row was always settled, not waiting to be retried"
        );
        assert_eq!(
            state("security"),
            "abandoned",
            "a routed review nobody was asked for stays the one revivable state"
        );
        assert_eq!(state("code"), "satisfied");

        // The identity that makes "already requested for this head" durable
        // has to survive the table rebuild, or v34 quietly undoes v33.
        let duplicate = conn.execute(
            insert,
            rusqlite::params!["o/r", 7, "code", "abc", "chau7", "requested", now],
        );
        assert!(
            duplicate.is_err(),
            "the one-review-per-head index must survive the rebuild"
        );
        assert!(
            conn.execute(
                insert,
                rusqlite::params!["o/r", 7, "code", "abc", "chau7", "pending", now],
            )
            .is_err(),
            "the state CHECK must survive the rebuild"
        );
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// The router used to report `pull_request_opened` for every tick, because
    /// it had nothing to compare against. v35 is that missing half: one row per
    /// pull request holding what the last tick saw, so the next one can name
    /// the transition instead of assuming it.
    #[test]
    fn v35_remembers_exactly_one_previous_observation_per_pull_request() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        for (index, sql) in MIGRATIONS[..34].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [(index + 1).to_string()],
            )
            .unwrap();
        }

        migrate(&conn).unwrap();

        let insert = "INSERT INTO pull_request_observations
             (repository, pr_number, head_commit, base_ref, is_draft, state,
              dismissed_reviews, observed_at)
             VALUES (?1, ?2, ?3, 'main', 0, 'open', 0, 1)";
        conn.execute(insert, rusqlite::params!["o/r", 7, "abc"])
            .unwrap();
        // Two observations of one pull request would make "what did we see
        // last time" ambiguous, and the derivation has no tiebreaker: it reads
        // one row or none. The key is what keeps the write an upsert.
        assert!(
            conn.execute(insert, rusqlite::params!["o/r", 7, "def"])
                .is_err(),
            "a pull request must have at most one remembered observation"
        );
        // Another pull request, and the same number in another repository, are
        // both different subjects.
        conn.execute(insert, rusqlite::params!["o/r", 8, "abc"])
            .unwrap();
        conn.execute(insert, rusqlite::params!["o/other", 7, "abc"])
            .unwrap();
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    /// The database this machine had on 2026-10-07: a build from the closed
    /// #564 stamped "v48" after adding `agent_provenance_json`, so #611's v48
    /// tables were never created and #613's v49 failed on the duplicate column.
    fn database_with_a_foreign_v48() -> Connection {
        let conn = migrated_through(47);
        conn.execute_batch(
            "ALTER TABLE coordinated_operations ADD COLUMN agent_provenance_json TEXT",
        )
        .unwrap();
        set_meta(&conn, "schema_version", 48);
        conn
    }

    fn repository_watch_tables_present(conn: &Connection) -> bool {
        TABLE_MIGRATIONS
            .iter()
            .flat_map(|(_, _, tables)| tables.iter())
            .all(|table| table_exists(conn, table).unwrap())
    }

    #[test]
    fn a_database_stamped_by_a_foreign_v48_opens_and_gains_the_real_v48_tables() {
        let conn = database_with_a_foreign_v48();
        assert!(!repository_watch_tables_present(&conn));

        migrate(&conn).unwrap();

        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
        assert!(repository_watch_tables_present(&conn));
        assert!(column_exists(&conn, "coordinated_operations", "agent_provenance_json").unwrap());
        assert!(table_exists(&conn, "repository_watches").unwrap());
    }

    #[test]
    fn a_current_database_missing_recorded_objects_is_repaired_on_open() {
        let conn = migrated_through(47);
        conn.execute_batch(
            "ALTER TABLE coordinated_operations ADD COLUMN agent_provenance_json TEXT",
        )
        .unwrap();
        set_meta(&conn, "schema_version", SCHEMA_VERSION);

        migrate(&conn).unwrap();

        assert!(repository_watch_tables_present(&conn));
    }

    #[test]
    fn a_current_database_repairs_v67_counter_columns_with_integer_defaults() {
        let conn = migrated();
        conn.execute_batch(
            "DROP TRIGGER sessions_trace_id_insert;
             ALTER TABLE sessions DROP COLUMN trace_id;
             ALTER TABLE sessions DROP COLUMN jj_change_id;
             ALTER TABLE sessions DROP COLUMN rebase_count;
             ALTER TABLE sessions DROP COLUMN conflict_count;
             ALTER TABLE sessions DROP COLUMN train_id;",
        )
        .unwrap();

        migrate(&conn).unwrap();

        for column in ["rebase_count", "conflict_count"] {
            let (column_type, not_null, default): (String, i64, Option<String>) = conn
                .query_row(
                    "SELECT type, \"notnull\", dflt_value
                     FROM pragma_table_info('sessions') WHERE name = ?1",
                    [column],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(column_type, "INTEGER");
            assert_eq!(not_null, 1);
            assert_eq!(default.as_deref(), Some("0"));
        }
        assert!(column_exists(&conn, "sessions", "trace_id").unwrap());
        assert!(column_exists(&conn, "sessions", "jj_change_id").unwrap());
        assert!(column_exists(&conn, "sessions", "train_id").unwrap());
        assert!(trigger_exists(&conn, "sessions_trace_id_insert").unwrap());
    }

    #[test]
    fn a_current_database_missing_the_unresolved_cohort_index_is_repaired_on_open() {
        let conn = migrated();
        conn.execute_batch("DROP INDEX cleanup_cohort_scan_rows_unresolved")
            .unwrap();
        assert!(!index_exists(&conn, "cleanup_cohort_scan_rows_unresolved").unwrap());

        migrate(&conn).unwrap();

        assert!(index_exists(&conn, "cleanup_cohort_scan_rows_unresolved").unwrap());
    }

    #[test]
    fn a_v59_database_missing_alias_checkpoint_columns_is_repaired_on_open() {
        let conn = migrated();
        conn.execute(
            "INSERT INTO cleanup_cohort_scans (
                 namespace, revision, generation, high_water_session_id,
                 after_session_id, complete, progress_at_ms
             ) VALUES ('legacy-v59', 7, 3, 19, 11, 0, 1234)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "ALTER TABLE cleanup_cohort_scans DROP COLUMN alias_refresh_generation;
             ALTER TABLE cleanup_cohort_scans DROP COLUMN progress_sequence;",
        )
        .unwrap();
        assert!(!column_exists(&conn, "cleanup_cohort_scans", "alias_refresh_generation").unwrap());
        assert!(!column_exists(&conn, "cleanup_cohort_scans", "progress_sequence").unwrap());

        migrate(&conn).unwrap();

        let (revision, generation, alias_generation, progress_sequence, after, progress): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = conn
            .query_row(
                "SELECT revision, generation, alias_refresh_generation,
                        progress_sequence, after_session_id, progress_at_ms
                 FROM cleanup_cohort_scans WHERE namespace = 'legacy-v59'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            (
                revision,
                generation,
                alias_generation,
                progress_sequence,
                after,
                progress
            ),
            (7, 3, 0, 0, 11, 1234)
        );
    }

    #[test]
    fn migrating_twice_is_a_no_op() {
        let conn = migrated_through(47);
        migrate(&conn).unwrap();
        let objects = |conn: &Connection| -> Vec<String> {
            let mut stmt = conn
                .prepare("SELECT type || ':' || name FROM sqlite_master ORDER BY 1")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = objects(&conn);
        migrate(&conn).unwrap();
        assert_eq!(objects(&conn), before);
        assert_eq!(current_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn idempotent_creates_rewrites_every_create_once() {
        let sql =
            "CREATE TABLE a (x);\nCREATE INDEX i ON a (x);\nCREATE TABLE IF NOT EXISTS b (y);";
        let out = idempotent_creates(sql);
        assert_eq!(out.matches("IF NOT EXISTS").count(), 3);
        assert!(!out.contains("IF NOT EXISTS IF NOT EXISTS"));
    }
}

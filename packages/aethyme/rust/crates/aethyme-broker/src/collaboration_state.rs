//! Retained collaboration state, kept apart from broker state and from every
//! legacy cleanup root (#656, plan §6.3, §10.1; D09, D18, D20, D25).
//!
//! ```text
//! <host state>/collaboration/
//!   .aethyme-collaboration-root.json
//!   <project key>/
//!     state.db          one database per project
//!     objects/, spool/  added by the archive and capture slices (#657, #658)
//! ```
//!
//! - **Location.** The root is derived from the host state directory only,
//!   never from a worktree container: no existing deleter enumerates the host
//!   state directory itself (L0 slice C §2-3), so a binary that predates this
//!   module cannot reach it. Opening refuses a root that equals, contains or
//!   lies inside a worktree container, the host cache or the repository
//!   checkout, and a root inside any Git working tree. A refusal names the
//!   setting to change; nothing is moved or repaired implicitly.
//! - **Ownership.** Directories are created `0700` and must stay owned by
//!   the caller with no group or other access; looser ones are refused, not
//!   repaired. A non-empty root without the root marker is refused as foreign.
//! - **Durability.** `state.db` runs in WAL mode with `synchronous=FULL` and
//!   `fullfsync`, so a returned commit has been flushed to the device where
//!   the platform offers that. The filesystem decides whether this is the
//!   supported profile; an unsupported one still opens, and says so in
//!   [`DurabilityProfile`] so a receipt can be labelled differently.
//! - **No cross-store transaction.** Nothing here attaches `broker.db` or
//!   any other database. A collaboration record may name a broker session
//!   as a plain value; it never relies on a write to `broker.db` landing
//!   with its own.

pub use crate::host_state::HostStateSource;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::path::{Path, PathBuf};

mod connection;
mod descriptions;
mod durability;
mod filesystem;
#[cfg(not(target_os = "macos"))]
use filesystem::SUPPORTED_FILESYSTEMS;
#[cfg(target_os = "macos")]
use filesystem::SUPPORTED_FILESYSTEMS;
mod directory_sync;
mod errors;
mod forbidden;
mod initialise;
mod inspect;
mod location;
mod private_files;
mod root;
mod schema_migrations;
mod snapshot;
mod store;

pub use connection::locate_for_repository;
pub(crate) use directory_sync::sync_directory;
use durability::assess;
use durability::configure;
pub use errors::CollaborationStateError;
use errors::io;
use errors::sqlite;
#[cfg(target_os = "macos")]
pub(crate) use filesystem::filesystem_of;
#[cfg(target_os = "linux")]
pub(crate) use filesystem::filesystem_of;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use filesystem::filesystem_of;
pub use forbidden::forbidden_roots;
use initialise::initialise;
pub(crate) use inspect::inspect_at;
pub use inspect::open_for_repository;
#[cfg(unix)]
use private_files::check_private;
#[cfg(not(unix))]
use private_files::check_private;
#[cfg(unix)]
use private_files::create_private_file;
#[cfg(not(unix))]
use private_files::create_private_file;
use root::check_location;
use root::ensure_private_directory;
use root::prepare_root;
use root::resolve;
use schema_migrations::MIGRATIONS;
pub use snapshot::inspect_for_repository;
pub(crate) use snapshot::inspect_store_for_repository;

/// The schema this binary writes.
pub const COLLABORATION_STATE_SCHEMA_VERSION: i64 = 32;

/// The oldest schema a database written by this binary can be read by.
/// Unlike `host-operations.db`, a newer database stays readable by an older
/// binary until a release raises this floor.
///
/// Raised to 4 with reclamation (#659): a schema 3 binary would capture
/// without the archive lock, the reuse refresh or the reclaimed-marker
/// clearing, so reclamation could remove source it had just named. Raised
/// to 5 with contribution context (#661): a schema 4 binary's reclamation
/// does not treat attached brief objects as roots, so it could remove the
/// brief of a live contribution. Raised to 6 with the context cache (#662):
/// a schema 5 binary indexes contributions without broad-risk postings and
/// purges no cached answer when a contribution stops being live, so a newer
/// binary could serve a cached answer a broad change should have
/// invalidated. No release shipped schemas 2 to 5, so nothing that exists
/// is locked out.
// Schema 6 reclamation cannot see local target roots and would delete live
// controller inputs. Such a binary must refuse this store before writing.
// Schema 8 has no budget ledger, and cannot guard retention while consumption is
// unknown. As with prior floors, stop old open clients before migration.
// Schema 9 does not honor external authority epochs. Quiesce it before restore.
// Schema 10 cannot enforce the configured verification producer catalogue.
// Schema 11 cannot fence unresolved source publication against retention release.
// Schema 17 reclamation cannot see independently retained native gate jobs.
// Schema 21 cannot interpret finite controller service appointments.
// Schema 22 cannot interpret explicit native-job root release.
// Schema 23 does not honor the permanent sensitive-response tombstone and
// could read, recapture, or export data after administrative removal.
// Schema 24 does not consume retained-capture notices at the appointed owner
// tick and could run a target while an accepted notice remains queued.
// Schema 26 introduces project/file mappings and immutable contribution
// revision heads. A schema-25 writer would replace a brief without advancing
// that head or rooting superseded brief objects, so stop it before writes.
// Schema 27 adds single-use, session-bound resolution imports and durable
// request identity. Schema 26 writers do not preserve that state or its roots.
// Schema 28 adds an immutable optional resolution-result link; schema 27
// writers can advance a linked wave without preserving that provenance.
// Schema 29 adds immutable Local resolution reservation proofs and their
// one-to-one shared-attempt bindings. Older writers cannot preserve managed
// resolution authority or its idempotency roots.
// Schema 30 adjusts only the v27 attempt-charge trigger to admit the managed
// resolver's existing NULL session label. It adds no columns or new encoding;
// it does not change the compatibility floor.
// Schema 31 adds confirmed project-association roots. Older reclamation
// writers cannot see those roots and could delete their canonical objects.
// Schema 32 adds only `blob_content_cache`, a rebuildable cache of Git blob
// ID to content digest. It does not change the compatibility floor: an older
// writer ignores it, and a cached row whose content object an older
// reclamation removed is dropped on its next use.
const MIN_COMPATIBLE_SCHEMA: i64 = 31;

const ROOT_DIRECTORY: &str = "collaboration";

/// Reconstruct the exact pre-schema-26 shape in historical migration fixtures
/// while preserving all schema-25 rows. Fixtures start from a current store,
/// so also remove schema-31 associations and schema-29, schema-28 and
/// schema-27 additions before lowering their version marker;
/// otherwise they model an impossible hybrid database and make the migration
/// add columns that the fixture already has. This is test setup only:
/// production migrations continue to reject malformed databases instead of
/// repairing them.
#[cfg(test)]
pub(crate) fn drop_identity_revision_schema_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    drop_resolution_schema_27_for_legacy_fixture(connection)?;
    connection.execute_batch(
        "DROP TABLE IF EXISTS contribution_revision_heads;
         DROP TABLE IF EXISTS contribution_revision_identity_bases;
         DROP TABLE IF EXISTS reclaimed_contribution_revisions;
         DROP TABLE IF EXISTS contribution_revisions;
         DROP TABLE IF EXISTS local_logical_contributions;
         DROP TABLE IF EXISTS local_project_associations;
         DROP TABLE IF EXISTS local_project_file_ids;
         DROP TABLE IF EXISTS local_project_bindings;
         DROP INDEX IF EXISTS capture_receipts_operation_lineage;",
    )?;

    let has_briefs: bool = connection.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM sqlite_master
             WHERE type='table' AND name='contribution_briefs'
         )",
        [],
        |row| row.get(0),
    )?;
    if has_briefs {
        let has_revision_column = {
            let mut statement = connection.prepare("PRAGMA table_info(contribution_briefs)")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
            let mut found = false;
            for column in rows {
                if column? == "revision_record_id" {
                    found = true;
                    break;
                }
            }
            found
        };
        if has_revision_column {
            connection
                .execute_batch("ALTER TABLE contribution_briefs DROP COLUMN revision_record_id;")?;
        }
    }
    Ok(())
}

/// Remove only schema-28 wave result references from a current test store.
/// Refuse before dropping triggers or columns if a result has been attached, so
/// a historical fixture cannot silently erase current provenance.
#[cfg(test)]
fn drop_resolution_schema_28_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    drop_resolution_schema_29_for_legacy_fixture(connection)?;
    if !fixture_table_exists(connection, "local_waves")? {
        return Ok(());
    }
    let has_result_id =
        fixture_column_exists(connection, "local_waves", "resolution_result_record_id")?;
    let has_result_object =
        fixture_column_exists(connection, "local_waves", "resolution_result_object")?;
    assert_eq!(
        has_result_id, has_result_object,
        "cannot downgrade a fixture with an incomplete schema-28 result pair"
    );
    if !has_result_id {
        return Ok(());
    }

    let has_v28_result_data: bool = connection.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM local_waves
             WHERE resolution_result_record_id IS NOT NULL
                OR resolution_result_object IS NOT NULL
         )",
        [],
        |row| row.get(0),
    )?;
    assert!(
        !has_v28_result_data,
        "cannot downgrade a fixture containing schema-28 resolution-result data"
    );

    connection.execute_batch(
        "DROP TRIGGER IF EXISTS local_waves_resolution_result_pair_insert;
         DROP TRIGGER IF EXISTS local_waves_resolution_result_pair_update;",
    )?;
    connection.execute_batch(
        "ALTER TABLE local_waves DROP COLUMN resolution_result_object;
         ALTER TABLE local_waves DROP COLUMN resolution_result_record_id;",
    )?;
    Ok(())
}

/// Remove the schema-31 association table from an empty current test store
/// before it becomes a historical fixture. Never discard a persisted
/// association while constructing a database from an older schema.
#[cfg(test)]
fn drop_project_association_schema_31_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    if !fixture_table_exists(connection, "local_project_associations")? {
        return Ok(());
    }
    let has_associations: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_project_associations)",
        [],
        |row| row.get(0),
    )?;
    assert!(
        !has_associations,
        "cannot downgrade a fixture containing schema-31 project associations"
    );
    connection.execute_batch("DROP TABLE local_project_associations;")?;
    Ok(())
}

/// Remove schema-29 managed-resolution authority from an empty current test
/// store before it becomes a historical fixture. Never hide or discard a
/// reservation proof, a selected root, or an attempt binding. The schema-31
/// association table is also removed because the fixture is subsequently
/// marked as an older schema.
#[cfg(test)]
fn drop_resolution_schema_29_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    drop_project_association_schema_31_for_legacy_fixture(connection)?;
    if !fixture_table_exists(connection, "local_resolution_reservation_proofs")? {
        return Ok(());
    }
    let has_authority: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_resolution_reservation_proofs)
             OR EXISTS(SELECT 1 FROM local_resolution_reservation_roots)
             OR EXISTS(SELECT 1 FROM local_managed_resolution_attempt_bindings)",
        [],
        |row| row.get(0),
    )?;
    assert!(
        !has_authority,
        "cannot downgrade a fixture containing schema-29 managed-resolution authority"
    );
    connection.execute_batch(
        "DROP TRIGGER IF EXISTS local_managed_resolution_binding_no_delete;
         DROP TRIGGER IF EXISTS local_managed_resolution_binding_immutable;
         DROP TRIGGER IF EXISTS local_managed_resolution_binding_matches_attempt;
         DROP TRIGGER IF EXISTS local_resolution_reservation_root_no_delete;
         DROP TRIGGER IF EXISTS local_resolution_reservation_root_immutable;
         DROP TRIGGER IF EXISTS local_resolution_reservation_proof_no_delete;
         DROP TRIGGER IF EXISTS local_resolution_reservation_proof_immutable;
         DROP TRIGGER IF EXISTS local_resolution_reservation_proof_scope;
         DROP TABLE IF EXISTS local_managed_resolution_attempt_bindings;
         DROP TABLE IF EXISTS local_resolution_reservation_roots;
         DROP TABLE IF EXISTS local_resolution_reservation_proofs;",
    )?;
    Ok(())
}

/// Remove schema-29, schema-28 and schema-27 additions from a current test
/// store before a fixture lowers `schema_version` to exercise an older migration. Keep the original
/// resolution-attempt columns and rows: an old database has those, while it
/// cannot contain the later async-ledger bindings or wave archive references.
/// Refuse to discard any actual v27 or v28 data so this helper cannot make a test's
/// current-state records disappear under the guise of a historical fixture.
#[cfg(test)]
fn drop_resolution_schema_27_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    drop_resolution_schema_28_for_legacy_fixture(connection)?;
    let has_attempts = fixture_table_exists(connection, "resolution_attempts")?;
    let has_waves = fixture_table_exists(connection, "local_waves")?;
    if !has_attempts && !has_waves {
        return Ok(());
    }

    connection.execute_batch(
        "DROP TRIGGER IF EXISTS resolution_attempts_require_v27_charge;
         DROP TRIGGER IF EXISTS resolution_attempts_legacy_rows_immutable;
         DROP TRIGGER IF EXISTS resolution_attempts_never_delete;
         DROP TRIGGER IF EXISTS resolution_attempts_identity_immutable;
         DROP TRIGGER IF EXISTS resolution_attempts_lifecycle_guard;
         DROP TRIGGER IF EXISTS local_waves_resolution_request_pair_insert;
         DROP TRIGGER IF EXISTS local_waves_resolution_request_pair_update;
         DROP TRIGGER IF EXISTS local_waves_composition_source_pair_insert;
         DROP TRIGGER IF EXISTS local_waves_composition_source_pair_update;
         DROP INDEX IF EXISTS resolution_attempts_async_token;
         DROP INDEX IF EXISTS resolution_attempts_session_client_key;",
    )?;

    let attempt_columns = [
        "async_token",
        "client_key",
        "session_label",
        "attempt_number",
        "request_sha256",
        "input_sha256",
        "input_manifest_sha256",
        "dispatch_limits",
        "response_sha256",
        "result_record_id",
        "result_sha256",
        "detail",
        "async_state",
    ];
    if has_attempts && fixture_column_exists(connection, "resolution_attempts", "async_token")? {
        let has_v27_attempt_data: bool = connection.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM resolution_attempts
                 WHERE async_token IS NOT NULL
                    OR client_key IS NOT NULL
                    OR session_label IS NOT NULL
                    OR attempt_number IS NOT NULL
                    OR request_sha256 IS NOT NULL
                    OR input_sha256 IS NOT NULL
                    OR input_manifest_sha256 IS NOT NULL
                    OR dispatch_limits IS NOT NULL
                    OR response_sha256 IS NOT NULL
                    OR result_record_id IS NOT NULL
                    OR result_sha256 IS NOT NULL
                    OR detail IS NOT NULL
                    OR async_state != 'settled'
             )",
            [],
            |row| row.get(0),
        )?;
        assert!(
            !has_v27_attempt_data,
            "cannot downgrade a fixture containing schema-27 resolution-attempt data"
        );
        for column in attempt_columns {
            if fixture_column_exists(connection, "resolution_attempts", column)? {
                connection.execute_batch(&format!(
                    "ALTER TABLE resolution_attempts DROP COLUMN {column};"
                ))?;
            }
        }
    }

    let wave_columns = [
        "resolution_request_record_id",
        "resolution_request_object",
        "composition_source_record_id",
        "composition_source_object",
    ];
    if has_waves
        && fixture_column_exists(connection, "local_waves", "resolution_request_record_id")?
    {
        let has_v27_wave_data: bool = connection.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM local_waves
                 WHERE resolution_request_record_id IS NOT NULL
                    OR resolution_request_object IS NOT NULL
                    OR composition_source_record_id IS NOT NULL
                    OR composition_source_object IS NOT NULL
             )",
            [],
            |row| row.get(0),
        )?;
        assert!(
            !has_v27_wave_data,
            "cannot downgrade a fixture containing schema-27 wave references"
        );
        for column in wave_columns {
            if fixture_column_exists(connection, "local_waves", column)? {
                connection
                    .execute_batch(&format!("ALTER TABLE local_waves DROP COLUMN {column};"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn fixture_table_exists(connection: &rusqlite::Connection, table: &str) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1
         )",
        [table],
        |row| row.get(0),
    )
}

#[cfg(test)]
fn fixture_column_exists(
    connection: &rusqlite::Connection,
    table: &str,
    column: &str,
) -> rusqlite::Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The file that marks a directory as a collaboration root.
pub const ROOT_MARKER: &str = ".aethyme-collaboration-root.json";

const ROOT_MARKER_KIND: &str = "aethyme-collaboration-root";

const STATE_DATABASE: &str = "state.db";

/// The directory name of one project under the collaboration root.
///
/// Opaque: lowercase ASCII letters, digits and `-`, at most 64 bytes. It will
/// be the enrolled ProjectId (#652; `proj:<base32>` stored as `proj-<base32>`)
/// and must never be the path-derived repository key, which changes when a
/// checkout moves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProjectKey(String);

/// Where the collaboration root came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "setting")]
pub enum RootSource {
    /// `<host state>/collaboration`, with the setting that chose the host
    /// state directory.
    HostState(HostStateSource),
    /// Named by the caller.
    Explicit,
}

/// The directory holding every project's collaboration state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollaborationRoot {
    path: PathBuf,
    source: RootSource,
}

/// A directory the collaboration root must stay disjoint from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForbiddenRoot {
    pub path: PathBuf,
    pub kind: ForbiddenKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForbiddenKind {
    /// Holds session worktree roots; the orphan sweep and storage reclaim
    /// enumerate its children.
    WorktreeContainer,
    /// Swept by gate-cache GC and by the operating system.
    HostCache,
    /// The repository checkout, including its `.aethyme/` runtime files.
    RepositoryCheckout,
}

/// How a forbidden root overlaps the collaboration root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlap {
    Equals,
    Inside,
    Contains,
}

/// What a returned commit survives on this filesystem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DurabilityProfile {
    /// The filesystem type as the kernel names it (`apfs`, `ext4`, ...).
    pub filesystem: String,
    /// False for network and FUSE mounts.
    pub local: bool,
    pub journal_mode: String,
    /// SQLite's `synchronous` level; 2 is `FULL`.
    pub synchronous: i64,
    /// Whether SQLite flushes with `F_FULLFSYNC` (macOS only).
    pub full_fsync: bool,
    /// True only when the filesystem and every setting match the supported
    /// profile documented in `local-v3-l2-state.md`.
    pub supported: bool,
    /// Why the profile is not supported, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limitation: Option<String>,
}

/// One project's collaboration database, open.
#[derive(Debug)]
pub struct CollaborationStore {
    project: ProjectKey,
    project_dir: PathBuf,
    connection: Connection,
    durability: DurabilityProfile,
    schema_version: i64,
}

impl CollaborationStore {
    /// Pretend the store sits on another filesystem profile.
    #[cfg(test)]
    pub(crate) fn set_durability_for_test(&mut self, profile: DurabilityProfile) {
        self.durability = profile;
    }
}

/// An existing project database opened read-only for inspection: no
/// pragmas, migrations, floor changes or created files.
#[derive(Debug)]
pub struct CollaborationSnapshot {
    pub project_dir: PathBuf,
    pub schema_version: i64,
    pub min_compatible_schema: i64,
    /// The stored schema is older than this binary's; the next writable
    /// open migrates it.
    pub needs_migration: bool,
    /// The profile writers open this database with: the filesystem, the
    /// stored journal mode, and the per-connection flush settings every
    /// writer applies (`synchronous=FULL`, `fullfsync`).
    pub durability: DurabilityProfile,
    connection: Connection,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;

    fn key(text: &str) -> ProjectKey {
        ProjectKey::parse(text).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn open(
        host: &Path,
        forbidden: &[ForbiddenRoot],
    ) -> Result<CollaborationStore, CollaborationStateError> {
        CollaborationStore::open(
            &CollaborationRoot::under_host_state(host),
            &key("proj-a"),
            forbidden,
        )
    }

    fn forbid(path: &Path, kind: ForbiddenKind) -> ForbiddenRoot {
        ForbiddenRoot {
            path: path.to_path_buf(),
            kind,
        }
    }

    #[test]
    fn project_keys_are_opaque_directory_names() {
        for good in ["a", "proj-7k2m", "0", &"x".repeat(64)] {
            assert!(ProjectKey::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-a",
            "A",
            "a/b",
            "..",
            "a.b",
            "proj:abc",
            &"x".repeat(65),
        ] {
            assert_eq!(
                ProjectKey::parse(bad).unwrap_err().code(),
                "invalid_project_key",
                "{bad}"
            );
        }
    }

    #[test]
    fn first_open_creates_a_private_marked_root_and_a_project_database() {
        let host = tempfile::tempdir().unwrap();
        let store = open(host.path(), &[]).unwrap();
        let root = host.path().join("collaboration");
        assert!(root.join(ROOT_MARKER).is_file());
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(store.project_dir()), 0o700);
        assert_eq!(mode(&store.project_dir().join("state.db")), 0o600);
        // SQLite gives its WAL the database's mode.
        assert_eq!(mode(&store.project_dir().join("state.db-wal")), 0o600);
        assert_eq!(store.schema_version(), COLLABORATION_STATE_SCHEMA_VERSION);

        let profile = store.durability();
        assert_eq!(profile.journal_mode, "wal");
        assert_eq!(profile.synchronous, 2);
        if cfg!(target_os = "macos") {
            assert!(profile.full_fsync);
        }
        assert_eq!(
            profile.supported,
            profile.limitation.is_none(),
            "{profile:?}"
        );
        assert_eq!(
            profile.receipt_label(),
            if profile.supported {
                "local_durable"
            } else {
                "local_unverified"
            }
        );

        // Schema DDL may instantiate SQLite's empty transient temp database.
        // There is exactly one persistent database and no attached shared DB.
        let databases: Vec<(String, String)> = store
            .connection
            .prepare("SELECT name,file FROM pragma_database_list ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let persistent: Vec<_> = databases
            .iter()
            .filter(|(name, _)| name != "temp")
            .collect();
        assert_eq!(
            persistent,
            [&(
                "main".into(),
                store
                    .project_dir()
                    .join("state.db")
                    .canonicalize()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned()
            )]
        );
        assert!(
            databases
                .iter()
                .all(|(name, file)| name != "temp" || file.is_empty())
        );
    }

    #[test]
    fn reopening_is_idempotent() {
        let host = tempfile::tempdir().unwrap();
        drop(open(host.path(), &[]).unwrap());
        let marker = std::fs::read(host.path().join("collaboration").join(ROOT_MARKER)).unwrap();
        let again = open(host.path(), &[]).unwrap();
        assert_eq!(again.schema_version(), COLLABORATION_STATE_SCHEMA_VERSION);
        assert_eq!(
            std::fs::read(host.path().join("collaboration").join(ROOT_MARKER)).unwrap(),
            marker
        );
    }

    /// The location rule is about where legacy cleanup can reach, so it is
    /// checked in every direction and through symlinks.
    #[test]
    fn a_root_overlapping_a_cleanup_root_is_refused() {
        let host = tempfile::tempdir().unwrap();
        let root = host.path().join("collaboration");
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("link-to-host");
        std::os::unix::fs::symlink(host.path(), &link).unwrap();
        let cases = [
            (
                forbid(&root, ForbiddenKind::WorktreeContainer),
                Overlap::Equals,
            ),
            (
                forbid(host.path(), ForbiddenKind::WorktreeContainer),
                Overlap::Inside,
            ),
            (forbid(&link, ForbiddenKind::HostCache), Overlap::Inside),
            (
                forbid(host.path(), ForbiddenKind::RepositoryCheckout),
                Overlap::Inside,
            ),
            (
                forbid(&root.join("proj-a/x"), ForbiddenKind::WorktreeContainer),
                Overlap::Contains,
            ),
        ];
        for (forbidden, expected) in cases {
            let error = open(host.path(), std::slice::from_ref(&forbidden)).unwrap_err();
            match &error {
                CollaborationStateError::Overlap { overlap, kind, .. } => {
                    assert_eq!((*overlap, *kind), (expected, forbidden.kind), "{error}");
                }
                other => panic!("{forbidden:?}: {other}"),
            }
            assert!(
                !root.exists(),
                "a refusal must create nothing: {forbidden:?}"
            );
        }
        // A sibling is not an overlap.
        open(
            host.path(),
            &[forbid(
                &host.path().join("worktrees"),
                ForbiddenKind::WorktreeContainer,
            )],
        )
        .unwrap();
    }

    #[test]
    fn a_root_inside_a_git_working_tree_is_refused() {
        let host = tempfile::tempdir().unwrap();
        std::fs::create_dir(host.path().join(".git")).unwrap();
        let error = open(&host.path().join("nested"), &[]).unwrap_err();
        assert_eq!(error.code(), "inside_git_worktree", "{error}");
    }

    #[test]
    fn loose_permissions_are_refused_not_repaired() {
        let host = tempfile::tempdir().unwrap();
        drop(open(host.path(), &[]).unwrap());
        let root = host.path().join("collaboration");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = open(host.path(), &[]).unwrap_err();
        assert_eq!(error.code(), "insecure_permissions", "{error}");
        assert_eq!(mode(&root), 0o755);

        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let project = root.join("proj-a");
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(
            open(host.path(), &[]).unwrap_err().code(),
            "insecure_permissions"
        );
    }

    #[test]
    fn an_unmarked_non_empty_root_is_foreign_and_left_alone() {
        let host = tempfile::tempdir().unwrap();
        let root = host.path().join("collaboration");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("someone-else.txt"), "keep\n").unwrap();
        assert_eq!(open(host.path(), &[]).unwrap_err().code(), "foreign_root");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn a_database_from_elsewhere_is_refused() {
        let host = tempfile::tempdir().unwrap();
        drop(open(host.path(), &[]).unwrap());
        let root = host.path().join("collaboration");

        // Copied into another project's place.
        std::fs::rename(root.join("proj-a"), root.join("proj-b")).unwrap();
        let error = CollaborationStore::open(
            &CollaborationRoot::under_host_state(host.path()),
            &key("proj-b"),
            &[],
        )
        .unwrap_err();
        assert_eq!(error.code(), "project_mismatch", "{error}");

        // Some other SQLite file.
        let project = root.join("proj-c");
        std::fs::create_dir(&project).unwrap();
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o700)).unwrap();
        Connection::open(project.join("state.db"))
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (x)")
            .unwrap();
        let error = CollaborationStore::open(
            &CollaborationRoot::under_host_state(host.path()),
            &key("proj-c"),
            &[],
        )
        .unwrap_err();
        assert_eq!(error.code(), "not_a_collaboration_database", "{error}");
    }

    /// A newer database stays readable until a release raises the floor; it
    /// never locks every older binary out the way an exact-version check does.
    #[test]
    fn a_newer_schema_opens_until_its_floor_passes_this_binary() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute(
                "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
                [(COLLABORATION_STATE_SCHEMA_VERSION + 1).to_string()],
            )
            .unwrap();
        drop(store);
        assert_eq!(
            open(host.path(), &[]).unwrap().schema_version(),
            COLLABORATION_STATE_SCHEMA_VERSION + 1
        );

        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute(
                "UPDATE meta SET value = ?1 WHERE key = 'min_compatible_schema'",
                [(COLLABORATION_STATE_SCHEMA_VERSION + 1).to_string()],
            )
            .unwrap();
        drop(store);
        let error = open(host.path(), &[]).unwrap_err();
        assert_eq!(error.code(), "schema_too_new", "{error}");
    }

    /// Schema 4 raises the floor, for new stores and for stores migrated from
    /// schema 3, so a binary that captures without the archive lock can no
    /// longer open a store that reclamation manages.
    #[test]
    fn the_floor_is_raised_for_new_and_migrated_stores() {
        let floor = |store: &CollaborationStore| -> i64 {
            store
                .read_connection()
                .query_row(
                    "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'min_compatible_schema'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        assert_eq!(floor(&store), MIN_COMPATIBLE_SCHEMA);
        // As a schema 3 binary left it.
        drop_resolution_schema_27_for_legacy_fixture(store.connection()).unwrap();
        crate::collaboration_sensitive::drop_sensitive_response_tables_for_legacy_fixture(
            store.connection(),
        )
        .unwrap();
        store
            .connection()
            .execute_batch(
                "DROP TABLE IF EXISTS reclaimed_contribution_revisions; DROP TABLE IF EXISTS contribution_revision_identity_bases; DROP TABLE IF EXISTS contribution_revision_heads; DROP TABLE IF EXISTS contribution_revisions; DROP TABLE IF EXISTS local_logical_contributions; DROP TABLE IF EXISTS local_project_associations; DROP TABLE IF EXISTS local_project_file_ids; DROP TABLE IF EXISTS local_project_bindings; DROP INDEX IF EXISTS capture_receipts_operation_lineage; DROP TABLE IF EXISTS contribution_briefs; DROP TABLE IF EXISTS local_capture_notice_outcomes; DROP TABLE IF EXISTS local_capture_notices; DROP TABLE local_native_gate_roots; DROP TABLE local_native_gate_jobs; DROP TABLE local_import_rehearsals; DROP TABLE local_imported_records; DROP TABLE local_imported_sources; DROP TABLE local_imports; DROP TABLE local_adoption_receipts; DROP TABLE local_agent_dispatches; DROP TABLE local_agent_reconciliations; DROP TABLE local_handoffs; DROP TABLE local_agent_sessions; DROP TABLE local_exchange_messages; DROP TABLE local_exchange_deliveries; DROP TABLE local_exchange_streams; DROP TABLE local_exchange_events; DROP TABLE local_exchange_projection; DROP TABLE local_exchange_observations; DROP TABLE local_exchange_bindings; DROP TRIGGER outbox_capture_insert; DROP TRIGGER outbox_capture_update; DROP TRIGGER outbox_capture_delete; DROP TABLE local_generation_roots; DROP TABLE local_generation_receipts; DROP TABLE local_generations; DROP TABLE local_acceptance_qualifications; DROP TABLE local_acceptance_receipts; DROP TABLE local_acceptance_bindings; DROP TABLE local_source_transport_receipts; DROP TABLE local_source_transports; DROP TABLE local_verification_evidence; DROP TABLE local_verifier_producers; DROP TABLE local_authority_state; DROP TABLE local_wave_arrivals;
                 DROP TABLE local_waves;
                 UPDATE meta SET value = '3' WHERE key = 'schema_version';
                 UPDATE meta SET value = '1' WHERE key = 'min_compatible_schema';",
            )
            .unwrap();
        drop(store);
        let store = open(host.path(), &[]).unwrap();
        assert_eq!(store.schema_version(), COLLABORATION_STATE_SCHEMA_VERSION);
        assert_eq!(floor(&store), MIN_COMPATIBLE_SCHEMA);
    }

    #[test]
    fn schema_twenty_three_migrates_capture_rows_without_rewriting_them() {
        use crate::collaboration_cli::project_test_support::BoundProjectFixture;

        let mut fixture = BoundProjectFixture::new().expect("real bound Local fixture");
        let base = fixture.bootstrap_commit.clone();
        let result = fixture
            .commit_file(
                "migration-sentinel.txt",
                b"capture survives schema 23 migration\n",
            )
            .expect("real committed result");
        fixture
            .capture_operation("op-schema23-preserved", &base, &result)
            .expect("real retained capture");
        let project = fixture.store.project().clone();
        let host_path = fixture.host.path().to_path_buf();
        let project_dir = fixture.store.project_dir().to_path_buf();
        let before: (String, String, String, String, String, i64) = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT receipt_record_id,receipt_sha256,lineage_record_id,
                        base_snapshot,result_snapshot,committed_ms
                 FROM capture_receipts WHERE operation_id='op-schema23-preserved'",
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
        drop(fixture.store);

        let connection = Connection::open(project_dir.join(STATE_DATABASE)).unwrap();
        drop_identity_revision_schema_for_legacy_fixture(&connection).unwrap();
        crate::collaboration_sensitive::drop_sensitive_response_tables_for_legacy_fixture(
            &connection,
        )
        .unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER IF EXISTS local_capture_notice_outcome_monotone;
                 DROP TABLE IF EXISTS local_capture_notice_outcomes;
                 DROP TABLE IF EXISTS local_capture_notices;
                 UPDATE meta SET value='23'
                     WHERE key IN ('schema_version','min_compatible_schema');",
            )
            .unwrap();
        drop(connection);

        let migrated = CollaborationStore::open(
            &CollaborationRoot::under_host_state(&host_path),
            &project,
            &[],
        )
        .unwrap();
        assert_eq!(
            migrated.schema_version(),
            COLLABORATION_STATE_SCHEMA_VERSION
        );
        let floor: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(floor, MIN_COMPATIBLE_SCHEMA);
        let after: (String, String, String, String, String, i64) = migrated
            .read_connection()
            .query_row(
                "SELECT receipt_record_id,receipt_sha256,lineage_record_id,
                        base_snapshot,result_snapshot,committed_ms
                 FROM capture_receipts WHERE operation_id='op-schema23-preserved'",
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
            after, before,
            "schema migration rewrote retained receipt authority"
        );
        let outbox_count: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT count(*) FROM outbox WHERE operation_id='op-schema23-preserved'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(outbox_count, 1);
    }

    /// Migrations run in list order and skip versions at or below the
    /// stored one, so a gap or a reordering would leave some store without
    /// a step. They must be 2, 3, ... up to this binary's version.
    #[test]
    fn migrations_are_contiguous_and_end_at_this_binarys_version() {
        let versions: Vec<i64> = MIGRATIONS.iter().map(|(version, _)| *version).collect();
        let expected: Vec<i64> = (2..=COLLABORATION_STATE_SCHEMA_VERSION).collect();
        assert_eq!(versions, expected);
        assert_eq!(MIN_COMPATIBLE_SCHEMA, 31);
        const { assert!(MIN_COMPATIBLE_SCHEMA <= COLLABORATION_STATE_SCHEMA_VERSION) };
        // The floor must cover both durable asynchronous roots and the new
        // canonical objects retained by project associations.
        const { assert!(MIN_COMPATIBLE_SCHEMA >= 31) };
    }

    #[test]
    fn schema_30_preserves_charges_and_only_allows_unlabeled_managed_attempts() {
        struct AttemptInput<'a> {
            decision_key: &'a str,
            resolver: &'a str,
            session_label: Option<&'a str>,
            async_token: Option<&'a str>,
            attempt_number: i64,
            async_state: &'a str,
            dispatch_limits: Option<&'a str>,
        }

        fn insert_attempt(
            connection: &rusqlite::Connection,
            input: AttemptInput<'_>,
        ) -> rusqlite::Result<usize> {
            connection.execute(
                "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,request_record_id,resolver,charged_ms,
                      async_token,client_key,session_label,attempt_number,request_sha256,
                      input_sha256,input_manifest_sha256,dispatch_limits,async_state)
                 VALUES (?1,'failed_checks','lineage-a','',?2,?3,456,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                rusqlite::params![
                    input.decision_key,
                    format!("request:{}", input.decision_key),
                    input.resolver,
                    input.async_token,
                    format!("client:{}", input.decision_key),
                    input.session_label,
                    input.attempt_number,
                    "a".repeat(64),
                    "b".repeat(64),
                    "c".repeat(64),
                    input.dispatch_limits,
                    input.async_state,
                ],
            )
        }

        fn attempt_row(
            connection: &rusqlite::Connection,
            decision_key: &str,
        ) -> Vec<rusqlite::types::Value> {
            connection
                .query_row(
                    "SELECT * FROM resolution_attempts WHERE decision_key=?1",
                    [decision_key],
                    |row| {
                        let mut values = Vec::with_capacity(row.as_ref().column_count());
                        for column in 0..row.as_ref().column_count() {
                            values.push(row.get::<_, rusqlite::types::Value>(column)?);
                        }
                        Ok(values)
                    },
                )
                .unwrap()
        }

        fn assert_charge_refused(result: rusqlite::Result<usize>, case: &str) {
            let error = result.unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("resolution attempt requires a v27 pre-dispatch charge"),
                "{case} must be rejected by the retained pre-dispatch guard: {error:?}"
            );
        }

        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        insert_attempt(
            store.connection(),
            AttemptInput {
                decision_key: "schema30-existing-charge",
                resolver: "manual",
                session_label: Some("operator session"),
                async_token: Some("schema30-existing-token"),
                attempt_number: 7,
                async_state: "exported",
                dispatch_limits: Some("{}"),
            },
        )
        .unwrap();
        let before = attempt_row(store.read_connection(), "schema30-existing-charge");

        // Recreate the exact v27 trigger and schema-29 marker. Migration 30
        // must replace that durable rule without rewriting prior charges.
        // The current fixture began at schema 31, so remove its empty v31-only
        // association table before representing the historical v29 database.
        drop_project_association_schema_31_for_legacy_fixture(store.connection()).unwrap();
        store
            .connection()
            .execute_batch(
                "DROP TRIGGER resolution_attempts_require_v27_charge;
                 UPDATE meta SET value='29' WHERE key='schema_version';
                 UPDATE meta SET value='29' WHERE key='min_compatible_schema';
                 CREATE TRIGGER resolution_attempts_require_v27_charge
                 BEFORE INSERT ON resolution_attempts
                 WHEN (NEW.attempt_number IS NULL OR NEW.attempt_number < 1
                       OR NEW.async_state = 'settled'
                       OR (NEW.async_token IS NOT NULL AND
                           (NEW.async_state != 'exported'
                            OR NEW.client_key IS NULL OR NEW.session_label IS NULL
                            OR NEW.request_sha256 IS NULL OR NEW.input_sha256 IS NULL
                            OR NEW.input_manifest_sha256 IS NULL OR NEW.dispatch_limits IS NULL)))
                  AND COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key='schema_version'), 0) >= 27
                 BEGIN
                     SELECT RAISE(ABORT, 'resolution attempt requires a v27 pre-dispatch charge');
                 END;",
            )
            .unwrap();
        assert_charge_refused(
            insert_attempt(
                store.connection(),
                AttemptInput {
                    decision_key: "schema30-managed-before-migration",
                    resolver: "local-managed-resolution",
                    session_label: None,
                    async_token: Some("schema30-managed-before-migration-token"),
                    attempt_number: 1,
                    async_state: "exported",
                    dispatch_limits: Some("{}"),
                },
            ),
            "schema-29 managed attempt before the migration",
        );
        drop(store);

        let mut migrated = open(host.path(), &[]).unwrap();
        assert_eq!(
            migrated.schema_version(),
            COLLABORATION_STATE_SCHEMA_VERSION
        );
        let floor: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(floor, MIN_COMPATIBLE_SCHEMA);
        assert_eq!(
            attempt_row(migrated.read_connection(), "schema30-existing-charge"),
            before,
            "schema 30 must preserve an already charged row exactly"
        );

        insert_attempt(
            migrated.connection(),
            AttemptInput {
                decision_key: "schema30-managed-valid",
                resolver: "local-managed-resolution",
                session_label: None,
                async_token: Some("schema30-managed-valid-token"),
                attempt_number: 1,
                async_state: "exported",
                dispatch_limits: Some("{}"),
            },
        )
        .expect("managed attempt keeps its intentionally null human session label");
        insert_attempt(
            migrated.connection(),
            AttemptInput {
                decision_key: "schema30-manual-valid",
                resolver: "manual",
                session_label: Some("operator session"),
                async_token: Some("schema30-manual-valid-token"),
                attempt_number: 1,
                async_state: "exported",
                dispatch_limits: Some("{}"),
            },
        )
        .expect("ordinary charged attempts still require and accept a session label");

        assert_charge_refused(
            insert_attempt(
                migrated.connection(),
                AttemptInput {
                    decision_key: "schema30-manual-missing-label",
                    resolver: "manual",
                    session_label: None,
                    async_token: Some("schema30-manual-missing-label-token"),
                    attempt_number: 1,
                    async_state: "exported",
                    dispatch_limits: Some("{}"),
                },
            ),
            "manual attempt with a null session label",
        );
        assert_charge_refused(
            insert_attempt(
                migrated.connection(),
                AttemptInput {
                    decision_key: "schema30-managed-with-label",
                    resolver: "local-managed-resolution",
                    session_label: Some("not a managed session"),
                    async_token: Some("schema30-managed-with-label-token"),
                    attempt_number: 1,
                    async_state: "exported",
                    dispatch_limits: Some("{}"),
                },
            ),
            "managed attempt with a non-null session label",
        );
        assert_charge_refused(
            insert_attempt(
                migrated.connection(),
                AttemptInput {
                    decision_key: "schema30-managed-invalid-number",
                    resolver: "local-managed-resolution",
                    session_label: None,
                    async_token: Some("schema30-managed-invalid-number-token"),
                    attempt_number: 0,
                    async_state: "exported",
                    dispatch_limits: Some("{}"),
                },
            ),
            "managed attempt with an invalid attempt number",
        );
        assert_charge_refused(
            insert_attempt(
                migrated.connection(),
                AttemptInput {
                    decision_key: "schema30-managed-settled",
                    resolver: "local-managed-resolution",
                    session_label: None,
                    async_token: Some("schema30-managed-settled-token"),
                    attempt_number: 1,
                    async_state: "settled",
                    dispatch_limits: Some("{}"),
                },
            ),
            "managed attempt that bypasses dispatch",
        );
        assert_charge_refused(
            insert_attempt(
                migrated.connection(),
                AttemptInput {
                    decision_key: "schema30-managed-missing-limits",
                    resolver: "local-managed-resolution",
                    session_label: None,
                    async_token: Some("schema30-managed-missing-limits-token"),
                    attempt_number: 1,
                    async_state: "exported",
                    dispatch_limits: None,
                },
            ),
            "managed attempt missing frozen dispatch limits",
        );
    }

    #[test]
    fn schema_29_preserves_shared_charges_and_binds_distinct_attempt_axes() {
        #[derive(Debug, PartialEq, Eq)]
        struct ProofSnapshot {
            reservation: String,
            target: String,
            issuer: String,
            authority_epoch: String,
            client_key: String,
            wave: String,
            expected_version: i64,
            request_record_id: String,
            request_object_sha256: String,
            composition_source_record_id: String,
            composition_source_object_sha256: String,
            input_manifest_object_sha256: String,
            trigger_sha256: String,
            project_policy: String,
            objective_policy: String,
            price_profile: String,
            dispatch_limits: String,
            reserved_envelope: Vec<u8>,
            reservation_attempt_limit: i64,
            deadline_ms: i64,
            created_ms: i64,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct BindingSnapshot {
            binding_id: String,
            reservation: String,
            attempt_id: i64,
            authority_epoch: String,
            reservation_version: i64,
            shared_attempt_number: i64,
            reservation_attempt_number: i64,
            route: String,
            created_ms: i64,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct ReservationSnapshot {
            target: String,
            revision: String,
            wave: String,
            phase: String,
            version: i64,
            attempts: i64,
            spent: Vec<u8>,
            receipt: Option<String>,
            detail: Option<String>,
            observed_overrun: Option<Vec<u8>>,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct AttemptSnapshot {
            attempt_id: i64,
            decision_key: String,
            kind: String,
            members: String,
            paths: String,
            request_record_id: String,
            resolver: String,
            outcome: Option<String>,
            charged_ms: i64,
            async_token: Option<String>,
            client_key: Option<String>,
            session_label: Option<String>,
            attempt_number: Option<i64>,
            request_sha256: Option<String>,
            input_sha256: Option<String>,
            input_manifest_sha256: Option<String>,
            dispatch_limits: Option<String>,
            response_sha256: Option<String>,
            result_record_id: Option<String>,
            result_sha256: Option<String>,
            detail: Option<String>,
            async_state: String,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct BindingAuthoritySnapshot {
            proof: ProofSnapshot,
            wave_target_revision: (String, String),
            roots: Vec<String>,
            bindings: Vec<BindingSnapshot>,
            reservation: ReservationSnapshot,
            attempts: Vec<AttemptSnapshot>,
        }

        fn snapshot(
            connection: &rusqlite::Connection,
            reservation: &str,
        ) -> rusqlite::Result<BindingAuthoritySnapshot> {
            let proof = connection.query_row(
                "SELECT reservation,target,issuer,authority_epoch,client_key,wave,expected_version,
                        request_record_id,request_object_sha256,
                        composition_source_record_id,composition_source_object_sha256,
                        input_manifest_object_sha256,trigger_sha256,project_policy,
                        objective_policy,price_profile,dispatch_limits,reserved_envelope,
                        reservation_attempt_limit,deadline_ms,created_ms
                 FROM local_resolution_reservation_proofs WHERE reservation=?1",
                [reservation],
                |row| {
                    Ok(ProofSnapshot {
                        reservation: row.get(0)?,
                        target: row.get(1)?,
                        issuer: row.get(2)?,
                        authority_epoch: row.get(3)?,
                        client_key: row.get(4)?,
                        wave: row.get(5)?,
                        expected_version: row.get(6)?,
                        request_record_id: row.get(7)?,
                        request_object_sha256: row.get(8)?,
                        composition_source_record_id: row.get(9)?,
                        composition_source_object_sha256: row.get(10)?,
                        input_manifest_object_sha256: row.get(11)?,
                        trigger_sha256: row.get(12)?,
                        project_policy: row.get(13)?,
                        objective_policy: row.get(14)?,
                        price_profile: row.get(15)?,
                        dispatch_limits: row.get(16)?,
                        reserved_envelope: row.get(17)?,
                        reservation_attempt_limit: row.get(18)?,
                        deadline_ms: row.get(19)?,
                        created_ms: row.get(20)?,
                    })
                },
            )?;
            let mut root_statement = connection.prepare(
                "SELECT lineage_record_id FROM local_resolution_reservation_roots
                 WHERE reservation=?1 ORDER BY lineage_record_id",
            )?;
            let roots: Vec<String> = root_statement
                .query_map([reservation], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let wave_target_revision = connection.query_row(
                "SELECT target,revision FROM local_waves WHERE wave=?1",
                [proof.wave.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let mut binding_statement = connection.prepare(
                "SELECT binding_id,reservation,attempt_id,authority_epoch,
                        reservation_version,shared_attempt_number,
                        reservation_attempt_number,route,created_ms
                 FROM local_managed_resolution_attempt_bindings
                 WHERE reservation=?1 ORDER BY binding_id",
            )?;
            let bindings = binding_statement
                .query_map([reservation], |row| {
                    Ok(BindingSnapshot {
                        binding_id: row.get(0)?,
                        reservation: row.get(1)?,
                        attempt_id: row.get(2)?,
                        authority_epoch: row.get(3)?,
                        reservation_version: row.get(4)?,
                        shared_attempt_number: row.get(5)?,
                        reservation_attempt_number: row.get(6)?,
                        route: row.get(7)?,
                        created_ms: row.get(8)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let reservation_state = connection.query_row(
                "SELECT target,revision,wave,phase,version,attempts,spent,receipt,detail,
                        observed_overrun
                 FROM local_budget_reservations
                 WHERE reservation=?1",
                [reservation],
                |row| {
                    Ok(ReservationSnapshot {
                        target: row.get(0)?,
                        revision: row.get(1)?,
                        wave: row.get(2)?,
                        phase: row.get(3)?,
                        version: row.get(4)?,
                        attempts: row.get(5)?,
                        spent: row.get(6)?,
                        receipt: row.get(7)?,
                        detail: row.get(8)?,
                        observed_overrun: row.get(9)?,
                    })
                },
            )?;
            let mut attempt_statement = connection.prepare(
                "SELECT attempt_id,decision_key,kind,members,paths,request_record_id,resolver,
                        outcome,charged_ms,async_token,client_key,session_label,attempt_number,
                        request_sha256,input_sha256,input_manifest_sha256,dispatch_limits,
                        response_sha256,result_record_id,result_sha256,detail,async_state
                 FROM resolution_attempts WHERE client_key=?1 ORDER BY attempt_id",
            )?;
            let attempts = attempt_statement
                .query_map([proof.client_key.as_str()], |row| {
                    Ok(AttemptSnapshot {
                        attempt_id: row.get(0)?,
                        decision_key: row.get(1)?,
                        kind: row.get(2)?,
                        members: row.get(3)?,
                        paths: row.get(4)?,
                        request_record_id: row.get(5)?,
                        resolver: row.get(6)?,
                        outcome: row.get(7)?,
                        charged_ms: row.get(8)?,
                        async_token: row.get(9)?,
                        client_key: row.get(10)?,
                        session_label: row.get(11)?,
                        attempt_number: row.get(12)?,
                        request_sha256: row.get(13)?,
                        input_sha256: row.get(14)?,
                        input_manifest_sha256: row.get(15)?,
                        dispatch_limits: row.get(16)?,
                        response_sha256: row.get(17)?,
                        result_record_id: row.get(18)?,
                        result_sha256: row.get(19)?,
                        detail: row.get(20)?,
                        async_state: row.get(21)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(BindingAuthoritySnapshot {
                proof,
                wave_target_revision,
                roots,
                bindings,
                reservation: reservation_state,
                attempts,
            })
        }

        fn insert_binding(
            connection: &rusqlite::Connection,
            binding_id: &str,
            reservation: &str,
            attempt_id: i64,
            shared_attempt_number: i64,
            reservation_attempt_number: i64,
        ) -> rusqlite::Result<usize> {
            connection.execute(
                "INSERT INTO local_managed_resolution_attempt_bindings
                     (binding_id,reservation,attempt_id,authority_epoch,
                      reservation_version,shared_attempt_number,
                      reservation_attempt_number,route,created_ms)
                 VALUES (?1,?2,?3,'epoch-1',1,?4,?5,
                         'local_managed_resolution_v1',101)",
                rusqlite::params![
                    binding_id,
                    reservation,
                    attempt_id,
                    shared_attempt_number,
                    reservation_attempt_number,
                ],
            )
        }

        // Fixtures vary each persisted route and attempt binding independently.
        #[allow(clippy::too_many_arguments)]
        fn insert_attempt_with_route(
            connection: &rusqlite::Connection,
            request_record_id: &str,
            request_sha: &str,
            manifest_sha: &str,
            client_key: &str,
            resolver: &str,
            session_label: Option<&str>,
            shared_attempt_number: i64,
        ) -> rusqlite::Result<i64> {
            connection.execute(
                "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,request_record_id,resolver,
                      charged_ms,attempt_number,request_sha256,input_manifest_sha256,
                      client_key,session_label,async_state)
                 VALUES ('decision:shared','failed_checks','lineage-a','',?1,
                         ?6,456,?7,?2,?3,?4,?5,'dispatching')",
                rusqlite::params![
                    request_record_id,
                    request_sha,
                    manifest_sha,
                    client_key,
                    session_label,
                    resolver,
                    shared_attempt_number
                ],
            )?;
            Ok(connection.last_insert_rowid())
        }

        fn insert_attempt(
            connection: &rusqlite::Connection,
            request_record_id: &str,
            request_sha: &str,
            manifest_sha: &str,
            client_key: &str,
            shared_attempt_number: i64,
        ) -> rusqlite::Result<i64> {
            insert_attempt_with_route(
                connection,
                request_record_id,
                request_sha,
                manifest_sha,
                client_key,
                "local-managed-resolution",
                None,
                shared_attempt_number,
            )
        }

        fn assert_rejected_without_mutation(
            connection: &rusqlite::Connection,
            reservation: &str,
            description: &str,
            insert: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<usize>,
        ) {
            let before = snapshot(connection, reservation).unwrap();
            assert!(
                insert(connection).is_err(),
                "{description} must be rejected"
            );
            let after = snapshot(connection, reservation).unwrap();
            assert_eq!(
                after, before,
                "{description} must not mutate proof, roots, bindings, or reservation state"
            );
        }

        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,request_record_id,resolver,
                      charged_ms,attempt_number,async_state)
                 VALUES ('decision:shared','failed_checks','lineage-a','',
                         'request:legacy','manual',123,1,'dispatching')",
                [],
            )
            .unwrap();
        drop_resolution_schema_29_for_legacy_fixture(store.connection()).unwrap();
        store
            .connection()
            .execute_batch(
                "UPDATE meta SET value='28'
                     WHERE key IN ('schema_version','min_compatible_schema');",
            )
            .unwrap();
        drop(store);

        let mut migrated = open(host.path(), &[]).unwrap();
        let legacy: (String, String, i64, Option<String>) = migrated
            .read_connection()
            .query_row(
                "SELECT request_record_id,async_state,attempt_number,async_token
                 FROM resolution_attempts WHERE decision_key='decision:shared'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            legacy,
            ("request:legacy".into(), "dispatching".into(), 1, None)
        );

        let request_sha = "a".repeat(64);
        let source_sha = "f".repeat(64);
        let manifest_sha = "b".repeat(64);
        let trigger_sha = "c".repeat(64);
        migrated
            .connection()
            .execute_batch(
                "INSERT INTO local_targets (target,issuer) VALUES ('target','issuer');
                 INSERT INTO local_target_revisions (revision,target,body)
                     VALUES ('revision','target',X'01');
                 INSERT INTO local_target_revisions (revision,target,body)
                     VALUES ('revision:other','target',X'11');
                 INSERT INTO local_targets (target,issuer)
                     VALUES ('target:other','issuer');
                 UPDATE local_targets SET active_revision='revision'
                     WHERE target='target';",
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_waves
                     (wave,target,revision,sequence,body,phase,
                      resolution_request_record_id,resolution_request_object,
                      composition_source_record_id,composition_source_object)
                 VALUES ('wave','target','revision',1,X'02','verifying',?1,?2,?3,?4)",
                rusqlite::params!["request:managed", request_sha, "source:managed", source_sha],
            )
            .unwrap();
        migrated
            .connection()
            .execute_batch(
                "INSERT INTO local_waves
                     (wave,target,revision,sequence,body,phase)
                 VALUES ('wave:wrong-target','target:other','revision',4,X'12','completed');
                 INSERT INTO local_waves
                     (wave,target,revision,sequence,body,phase)
                 VALUES ('wave:wrong-revision','target','revision:other',2,X'13','completed');",
            )
            .unwrap();
        migrated
            .connection()
            .execute_batch(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:wrong-wave-target','nonce:wrong-wave-target',
                         'target','revision','wave:wrong-target',
                         'reservation:wrong-wave-target',NULL,X'14',
                         'completion_pending',X'00',1,1);
                 INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:wrong-wave-revision','nonce:wrong-wave-revision',
                         'target','revision','wave:wrong-revision',
                         'reservation:wrong-wave-revision',NULL,X'15',
                         'completion_pending',X'00',1,1);",
            )
            .unwrap();
        let wrong_wave_target_proof = migrated.connection().execute(
            "INSERT INTO local_resolution_reservation_proofs
                 (reservation,target,issuer,authority_epoch,client_key,wave,expected_version,
                  request_record_id,request_object_sha256,composition_source_record_id,
                  composition_source_object_sha256,input_manifest_object_sha256,
                  trigger_sha256,project_policy,objective_policy,price_profile,
                  dispatch_limits,reserved_envelope,reservation_attempt_limit,
                  deadline_ms,created_ms)
             VALUES ('reservation:wrong-wave-target','target','issuer','epoch-1',
                     'client-key:wrong-wave-target','wave:wrong-target',0,
                     'request:managed',?1,'source:managed',?2,?3,?4,
                     'project-policy','objective-policy','price-profile',
                     'v1:1024:10:1024:4096:1024',X'16',1,999,100)",
            rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
        );
        assert!(
            wrong_wave_target_proof.is_err(),
            "a proof cannot bind a reservation to a wave for another target"
        );
        let wrong_wave_target_proof_count: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_resolution_reservation_proofs
                 WHERE reservation='reservation:wrong-wave-target'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(wrong_wave_target_proof_count, 0);
        let wrong_wave_revision_proof = migrated.connection().execute(
            "INSERT INTO local_resolution_reservation_proofs
                 (reservation,target,issuer,authority_epoch,client_key,wave,expected_version,
                  request_record_id,request_object_sha256,composition_source_record_id,
                  composition_source_object_sha256,input_manifest_object_sha256,
                  trigger_sha256,project_policy,objective_policy,price_profile,
                  dispatch_limits,reserved_envelope,reservation_attempt_limit,
                  deadline_ms,created_ms)
             VALUES ('reservation:wrong-wave-revision','target','issuer','epoch-1',
                     'client-key:wrong-wave-revision','wave:wrong-revision',0,
                     'request:managed',?1,'source:managed',?2,?3,?4,
                     'project-policy','objective-policy','price-profile',
                     'v1:1024:10:1024:4096:1024',X'17',1,999,100)",
            rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
        );
        assert!(
            wrong_wave_revision_proof.is_err(),
            "a proof cannot bind a reservation to a different wave revision"
        );
        let wrong_wave_revision_proof_count: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_resolution_reservation_proofs
                 WHERE reservation='reservation:wrong-wave-revision'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(wrong_wave_revision_proof_count, 0);
        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation','nonce','target','revision','wave',
                         'reservation',NULL,X'03','completion_pending',X'00',1,1)",
                [],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:stale-version','nonce:stale-version','target',
                         'revision','wave','reservation:stale-version',NULL,X'0d',
                         'reserved',X'00',0,0)",
                [],
            )
            .unwrap();
        let stale_version_proof = migrated.connection().execute(
            "INSERT INTO local_resolution_reservation_proofs
                 (reservation,target,issuer,authority_epoch,client_key,wave,expected_version,
                  request_record_id,request_object_sha256,composition_source_record_id,
                  composition_source_object_sha256,input_manifest_object_sha256,
                  trigger_sha256,project_policy,objective_policy,price_profile,
                  dispatch_limits,reserved_envelope,reservation_attempt_limit,
                  deadline_ms,created_ms)
             VALUES ('reservation:stale-version','target','issuer','epoch-1',
                     'client-key:stale-version','wave',1,'request:managed',?1,
                     'source:managed',?2,?3,?4,'project-policy','objective-policy',
                     'price-profile','v1:1024:10:1024:4096:1024',X'0e',1,999,100)",
            rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
        );
        assert!(
            stale_version_proof.is_err(),
            "proof creation must bind the expected current target version"
        );
        let stale_version_proof_count: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_resolution_reservation_proofs
                 WHERE reservation='reservation:stale-version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stale_version_proof_count, 0);
        migrated
            .connection()
            .execute(
                "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,request_record_id,resolver,
                      charged_ms,attempt_number,request_sha256,input_manifest_sha256,
                      client_key,async_state)
                 VALUES ('decision:shared','failed_checks','lineage-a','',
                         'request:managed','local-managed-resolution',456,2,?1,?2,
                         'client-key','dispatching')",
                rusqlite::params![request_sha, manifest_sha],
            )
            .unwrap();
        let attempt_id = migrated.connection().last_insert_rowid();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_proofs
                     (reservation,target,issuer,authority_epoch,client_key,wave,
                      expected_version,request_record_id,request_object_sha256,composition_source_record_id,
                      composition_source_object_sha256,input_manifest_object_sha256,
                      trigger_sha256,project_policy,objective_policy,price_profile,
                      dispatch_limits,reserved_envelope,reservation_attempt_limit,
                      deadline_ms,created_ms)
                 VALUES ('reservation','target','issuer','epoch-1','client-key','wave',0,
                         'request:managed',?1,'source:managed',?2,?3,?4,
                         'project-policy','objective-policy',
                         'price-profile','v1:1024:10:1024:4096:1024',X'04',1,999,100)",
                rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_roots
                     (reservation,lineage_record_id) VALUES ('reservation','lineage-a')",
                [],
            )
            .unwrap();

        // Each invalid insert reaches the binding predicate for the intended
        // proof axis before the valid row is created below.
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wrong shared comparable attempt number",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-shared-attempt",
                    "reservation",
                    attempt_id,
                    1,
                    1,
                )
            },
        );

        // Keep NEW.reservation_attempt_number valid and vary the persisted
        // reservation count, so the r.attempts equality guard is what rejects
        // the insert (rather than the binding column CHECK).
        migrated
            .connection()
            .execute(
                "UPDATE local_budget_reservations SET attempts=2
                 WHERE reservation='reservation'",
                [],
            )
            .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wrong Local reservation attempt count",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-reservation-attempt",
                    "reservation",
                    attempt_id,
                    2,
                    1,
                )
            },
        );
        let attempts_after_rejection: i64 = migrated
            .connection()
            .query_row(
                "SELECT attempts FROM local_budget_reservations
                 WHERE reservation='reservation'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            attempts_after_rejection, 2,
            "the failed binding must not change the persisted Local attempt count"
        );
        migrated
            .connection()
            .execute(
                "UPDATE local_budget_reservations SET attempts=1
                 WHERE reservation='reservation'",
                [],
            )
            .unwrap();

        // The wrapper source pair is current-wave authority too. A matching
        // charged attempt cannot be bound to a different frozen source.
        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:wrong-source','nonce:wrong-source','target',
                         'revision','wave','reservation:wrong-source',NULL,X'09',
                         'completion_pending',X'00',1,1)",
                [],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_proofs
                     (reservation,target,issuer,authority_epoch,client_key,wave,
                      expected_version,request_record_id,request_object_sha256,composition_source_record_id,
                      composition_source_object_sha256,input_manifest_object_sha256,
                      trigger_sha256,project_policy,objective_policy,price_profile,
                      dispatch_limits,reserved_envelope,reservation_attempt_limit,
                      deadline_ms,created_ms)
                 VALUES ('reservation:wrong-source','target','issuer','epoch-1',
                         'client-key:wrong-source','wave',0,'request:managed',?1,
                         'source:wrong',?2,?3,?4,'project-policy','objective-policy',
                         'price-profile','v1:1024:10:1024:4096:1024',X'0a',1,999,100)",
                rusqlite::params![request_sha, &"0".repeat(64), manifest_sha, trigger_sha],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_roots
                     (reservation,lineage_record_id)
                 VALUES ('reservation:wrong-source','lineage-a')",
                [],
            )
            .unwrap();
        let wrong_source_attempt = insert_attempt(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &manifest_sha,
            "client-key:wrong-source",
            3,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation:wrong-source",
            "wrong composition source wrapper identity",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-source",
                    "reservation:wrong-source",
                    wrong_source_attempt,
                    3,
                    1,
                )
            },
        );

        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:wrong-source-object','nonce:wrong-source-object',
                         'target','revision','wave','reservation:wrong-source-object',
                         NULL,X'0b','completion_pending',X'00',1,1)",
                [],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_proofs
                     (reservation,target,issuer,authority_epoch,client_key,wave,
                      expected_version,request_record_id,request_object_sha256,composition_source_record_id,
                      composition_source_object_sha256,input_manifest_object_sha256,
                      trigger_sha256,project_policy,objective_policy,price_profile,
                      dispatch_limits,reserved_envelope,reservation_attempt_limit,
                      deadline_ms,created_ms)
                 VALUES ('reservation:wrong-source-object','target','issuer','epoch-1',
                         'client-key:wrong-source-object','wave',0,'request:managed',?1,
                         'source:managed',?2,?3,?4,'project-policy','objective-policy',
                         'price-profile','v1:1024:10:1024:4096:1024',X'0c',1,999,100)",
                rusqlite::params![request_sha, &"0".repeat(64), manifest_sha, trigger_sha],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_roots
                     (reservation,lineage_record_id)
                 VALUES ('reservation:wrong-source-object','lineage-a')",
                [],
            )
            .unwrap();
        let wrong_source_object_attempt = insert_attempt(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &manifest_sha,
            "client-key:wrong-source-object",
            3,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation:wrong-source-object",
            "wrong composition source object digest",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-source-object",
                    "reservation:wrong-source-object",
                    wrong_source_object_attempt,
                    3,
                    1,
                )
            },
        );

        let wrong_request_record_attempt = insert_attempt(
            migrated.connection(),
            "request:other",
            &request_sha,
            &manifest_sha,
            "client-key",
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wrong request record ID",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-request-record",
                    "reservation",
                    wrong_request_record_attempt,
                    2,
                    1,
                )
            },
        );

        let wrong_request_object_attempt = insert_attempt(
            migrated.connection(),
            "request:managed",
            &"d".repeat(64),
            &manifest_sha,
            "client-key",
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wrong request object digest",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-request-object",
                    "reservation",
                    wrong_request_object_attempt,
                    2,
                    1,
                )
            },
        );

        let wrong_manifest_object_attempt = insert_attempt(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &"e".repeat(64),
            "client-key",
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wrong manifest object digest",
            |connection| {
                insert_binding(
                    connection,
                    "binding:wrong-manifest-object",
                    "reservation",
                    wrong_manifest_object_attempt,
                    2,
                    1,
                )
            },
        );

        let manual_attempt = insert_attempt_with_route(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &manifest_sha,
            "client-key",
            "manual",
            None,
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "manual attempt cannot receive a managed binding",
            |connection| {
                insert_binding(
                    connection,
                    "binding:manual-attempt",
                    "reservation",
                    manual_attempt,
                    2,
                    1,
                )
            },
        );

        let labeled_managed_attempt = insert_attempt_with_route(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &manifest_sha,
            "client-key",
            "local-managed-resolution",
            Some("manual-session"),
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "session-labeled attempt cannot receive a managed binding",
            |connection| {
                insert_binding(
                    connection,
                    "binding:labeled-attempt",
                    "reservation",
                    labeled_managed_attempt,
                    2,
                    1,
                )
            },
        );

        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:no-roots','nonce:no-roots','target','revision',
                         'wave','reservation:no-roots',NULL,X'07',
                         'completion_pending',X'00',1,1)",
                [],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "INSERT INTO local_resolution_reservation_proofs
                     (reservation,target,issuer,authority_epoch,client_key,wave,
                      expected_version,request_record_id,request_object_sha256,composition_source_record_id,
                      composition_source_object_sha256,input_manifest_object_sha256,
                      trigger_sha256,project_policy,objective_policy,price_profile,
                      dispatch_limits,reserved_envelope,reservation_attempt_limit,
                      deadline_ms,created_ms)
                 VALUES ('reservation:no-roots','target','issuer','epoch-1',
                         'client-key:no-roots','wave',0,'request:managed',?1,
                         'source:managed',?2,?3,?4,
                         'project-policy','objective-policy','price-profile',
                         'v1:1024:10:1024:4096:1024',X'08',1,999,100)",
                rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
            )
            .unwrap();
        let no_roots_attempt = insert_attempt(
            migrated.connection(),
            "request:managed",
            &request_sha,
            &manifest_sha,
            "client-key:no-roots",
            2,
        )
        .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation:no-roots",
            "binding without selected lineage roots",
            |connection| {
                insert_binding(
                    connection,
                    "binding:no-roots",
                    "reservation:no-roots",
                    no_roots_attempt,
                    2,
                    1,
                )
            },
        );

        // Recheck reservation and wave identity at binding time too. The
        // proof was valid when inserted; these direct fixture mutations model
        // stale or corrupted state reaching the durable trigger boundary.
        migrated
            .connection()
            .execute_batch(
                "UPDATE local_targets SET active_revision='revision:other'
                 WHERE target='target';
                 UPDATE local_budget_reservations SET revision='revision:other'
                 WHERE reservation='reservation';",
            )
            .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wave revision must still match the reservation revision",
            |connection| {
                insert_binding(
                    connection,
                    "binding:stale-reservation-revision",
                    "reservation",
                    attempt_id,
                    2,
                    1,
                )
            },
        );
        migrated
            .connection()
            .execute_batch(
                "UPDATE local_targets SET active_revision='revision'
                 WHERE target='target';
                 UPDATE local_budget_reservations SET revision='revision'
                 WHERE reservation='reservation';
                 UPDATE local_waves SET target='target:other' WHERE wave='wave';",
            )
            .unwrap();
        assert_rejected_without_mutation(
            migrated.connection(),
            "reservation",
            "wave target must still match the proof target",
            |connection| {
                insert_binding(
                    connection,
                    "binding:stale-wave-target",
                    "reservation",
                    attempt_id,
                    2,
                    1,
                )
            },
        );
        migrated
            .connection()
            .execute(
                "UPDATE local_waves SET target='target' WHERE wave='wave'",
                [],
            )
            .unwrap();

        insert_binding(
            migrated.connection(),
            "binding",
            "reservation",
            attempt_id,
            2,
            1,
        )
        .unwrap();
        let counters: (i64, i64) = migrated
            .read_connection()
            .query_row(
                "SELECT shared_attempt_number,reservation_attempt_number
                 FROM local_managed_resolution_attempt_bindings WHERE binding_id='binding'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counters, (2, 1));

        let duplicate_binding = migrated.connection().execute(
            "INSERT INTO local_managed_resolution_attempt_bindings
                 (binding_id,reservation,attempt_id,authority_epoch,
                  reservation_version,shared_attempt_number,
                  reservation_attempt_number,route,created_ms)
             VALUES ('binding:duplicate','reservation',?1,'epoch-1',1,2,1,
                     'local_managed_resolution_v1',102)",
            [attempt_id],
        );
        assert!(
            duplicate_binding.is_err(),
            "a managed reservation binds once"
        );
        let changed_proof = migrated.connection().execute(
            "UPDATE local_resolution_reservation_proofs
             SET composition_source_record_id='source:changed'
             WHERE reservation='reservation'",
            [],
        );
        assert!(
            changed_proof.is_err(),
            "the exact request/source proof is immutable"
        );
        let changed_request_proof = migrated.connection().execute(
            "UPDATE local_resolution_reservation_proofs
             SET request_record_id='request:changed' WHERE reservation='reservation'",
            [],
        );
        assert!(
            changed_request_proof.is_err(),
            "the exact request proof is immutable"
        );
        let appended_root = migrated.connection().execute(
            "INSERT INTO local_resolution_reservation_roots
                 (reservation,lineage_record_id) VALUES ('reservation','lineage-b')",
            [],
        );
        assert!(
            appended_root.is_err(),
            "the selected root set closes at binding"
        );
        migrated
            .connection()
            .execute(
                "INSERT INTO local_budget_reservations
                     (reservation,nonce,target,revision,wave,root,parent,body,
                      phase,spent,attempts,version)
                 VALUES ('reservation:retry','nonce:retry','target','revision','wave',
                         'reservation:retry',NULL,X'05','reserved',X'00',0,0)",
                [],
            )
            .unwrap();
        let cross_epoch_key = migrated.connection().execute(
            "INSERT INTO local_resolution_reservation_proofs
                 (reservation,target,issuer,authority_epoch,client_key,wave,
                  expected_version,request_record_id,request_object_sha256,composition_source_record_id,
                  composition_source_object_sha256,input_manifest_object_sha256,
                  trigger_sha256,project_policy,objective_policy,price_profile,
                  dispatch_limits,reserved_envelope,reservation_attempt_limit,
                  deadline_ms,created_ms)
             VALUES ('reservation:retry','target','issuer','epoch-2','client-key','wave',0,
                     'request:other',?1,'source:other',?2,?3,?4,
                     'project-policy','objective-policy',
                     'price-profile','v1:1024:10:1024:4096:1024',X'06',1,999,102)",
            rusqlite::params![request_sha, source_sha, manifest_sha, trigger_sha],
        );
        assert!(
            cross_epoch_key.is_err(),
            "idempotency scope remains stable across authority epochs"
        );
    }

    #[test]
    fn schema_28_migrates_existing_waves_with_null_result_references() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute_batch(
                "INSERT INTO local_targets (target, issuer) VALUES ('target', 'issuer');
                 INSERT INTO local_target_revisions (revision, target, body)
                     VALUES ('revision', 'target', X'01');
                 INSERT INTO local_waves
                     (wave, target, revision, sequence, body, phase,
                      resolution_request_record_id, resolution_request_object)
                     VALUES ('wave', 'target', 'revision', 1, X'02', 'verifying',
                             'request:legacy', '1111111111111111111111111111111111111111111111111111111111111111');",
            )
            .unwrap();
        drop_resolution_schema_28_for_legacy_fixture(store.connection()).unwrap();
        store
            .connection()
            .execute_batch(
                "UPDATE meta SET value = '27'
                 WHERE key IN ('schema_version', 'min_compatible_schema');",
            )
            .unwrap();
        drop(store);

        let migrated = open(host.path(), &[]).unwrap();
        let wave: (
            String,
            String,
            String,
            String,
            Vec<u8>,
            Option<String>,
            Option<String>,
        ) = migrated
            .read_connection()
            .query_row(
                "SELECT wave,target,revision,phase,body,
                            resolution_result_record_id,resolution_result_object
                     FROM local_waves WHERE wave='wave'",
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
            wave,
            (
                "wave".into(),
                "target".into(),
                "revision".into(),
                "verifying".into(),
                vec![2],
                None,
                None,
            )
        );
        assert_eq!(
            migrated.schema_version(),
            COLLABORATION_STATE_SCHEMA_VERSION
        );
    }

    #[test]
    fn schema_28_rebuild_preserves_native_gate_jobs_roots_and_foreign_keys() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute_batch(
                "INSERT INTO local_targets (target, issuer) VALUES ('target', 'issuer');
                 INSERT INTO local_targets (target, issuer) VALUES ('target:unknown', 'issuer');
                 INSERT INTO local_target_revisions (revision, target, body)
                     VALUES ('revision', 'target', X'01');
                 INSERT INTO local_target_revisions (revision, target, body)
                     VALUES ('revision:unknown', 'target:unknown', X'07');
                 INSERT INTO local_waves
                     (wave, target, revision, sequence, body, phase)
                     VALUES ('wave', 'target', 'revision', 1, X'02', 'verifying');
                 INSERT INTO local_waves
                     (wave, target, revision, sequence, body, phase)
                     VALUES ('wave:unknown', 'target:unknown', 'revision:unknown', 1, X'08', 'verifying');

                 DROP TRIGGER local_native_gate_no_dispatch_after_root_release;
                 DROP INDEX local_native_gate_jobs_by_wave;
                 DROP TABLE local_native_gate_roots;
                 DROP TABLE local_native_gate_jobs;
                 CREATE TABLE local_native_gate_jobs (
                     id TEXT PRIMARY KEY NOT NULL,
                     wave TEXT NOT NULL UNIQUE REFERENCES local_waves(wave),
                     target TEXT NOT NULL, revision TEXT NOT NULL, epoch TEXT NOT NULL,
                     body BLOB NOT NULL,
                     state TEXT NOT NULL CHECK(state IN ('prepared','dispatching','completed','unknown')),
                     observation BLOB,
                     roots_released_ms INTEGER
                 ) STRICT;
                 CREATE TABLE local_native_gate_roots (
                     job TEXT NOT NULL REFERENCES local_native_gate_jobs(id),
                     kind TEXT NOT NULL, reference TEXT NOT NULL,
                     PRIMARY KEY(job,kind,reference)
                 ) STRICT;
                 CREATE TRIGGER local_native_gate_no_dispatch_after_root_release
                 BEFORE UPDATE OF state ON local_native_gate_jobs
                 WHEN OLD.roots_released_ms IS NOT NULL AND NEW.state<>OLD.state
                 BEGIN SELECT RAISE(ABORT, 'native gate roots were released'); END;
                 INSERT INTO local_native_gate_jobs
                     (id,wave,target,revision,epoch,body,state,observation,roots_released_ms)
                     VALUES ('job:legacy','wave','target','revision','epoch',X'0304',
                             'completed',X'0506',1234);
                 INSERT INTO local_native_gate_roots VALUES
                     ('job:legacy','snapshot','sha256:subject'),
                     ('job:legacy','object','0123456789abcdef');
                 INSERT INTO local_native_gate_jobs
                     (id,wave,target,revision,epoch,body,state,observation,roots_released_ms)
                     VALUES ('job:unknown','wave:unknown','target:unknown','revision:unknown','epoch',X'090a',
                             'unknown',X'0b0c',NULL);
                 INSERT INTO local_native_gate_roots VALUES
                     ('job:unknown','snapshot','sha256:unknown');",
            )
            .unwrap();
        drop_resolution_schema_28_for_legacy_fixture(store.connection()).unwrap();
        store
            .connection()
            .execute_batch(
                "UPDATE meta SET value = '27'
                 WHERE key IN ('schema_version', 'min_compatible_schema');",
            )
            .unwrap();
        drop(store);

        let mut migrated = open(host.path(), &[]).unwrap();
        #[derive(Debug, PartialEq, Eq)]
        struct LegacyGateJob {
            id: String,
            wave: String,
            target: String,
            revision: String,
            epoch: String,
            body: Vec<u8>,
            state: String,
            observation: Option<Vec<u8>>,
            roots_released_ms: Option<i64>,
        }
        let job = migrated
            .read_connection()
            .query_row(
                "SELECT id,wave,target,revision,epoch,body,state,observation,roots_released_ms
                 FROM local_native_gate_jobs WHERE id='job:legacy'",
                [],
                |row| {
                    Ok(LegacyGateJob {
                        id: row.get(0)?,
                        wave: row.get(1)?,
                        target: row.get(2)?,
                        revision: row.get(3)?,
                        epoch: row.get(4)?,
                        body: row.get(5)?,
                        state: row.get(6)?,
                        observation: row.get(7)?,
                        roots_released_ms: row.get(8)?,
                    })
                },
            )
            .unwrap();
        assert_eq!(
            job,
            LegacyGateJob {
                id: "job:legacy".into(),
                wave: "wave".into(),
                target: "target".into(),
                revision: "revision".into(),
                epoch: "epoch".into(),
                body: vec![3, 4],
                state: "completed".into(),
                observation: Some(vec![5, 6]),
                roots_released_ms: Some(1234),
            }
        );
        let roots: Vec<(String, String, String)> = migrated
            .read_connection()
            .prepare(
                "SELECT job,kind,reference FROM local_native_gate_roots ORDER BY kind,reference",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            roots,
            vec![
                (
                    "job:legacy".into(),
                    "object".into(),
                    "0123456789abcdef".into()
                ),
                (
                    "job:legacy".into(),
                    "snapshot".into(),
                    "sha256:subject".into()
                ),
                (
                    "job:unknown".into(),
                    "snapshot".into(),
                    "sha256:unknown".into()
                ),
            ]
        );
        let unknown_job: (String, Option<Vec<u8>>, Option<i64>) = migrated
            .read_connection()
            .query_row(
                "SELECT state,observation,roots_released_ms FROM local_native_gate_jobs
                 WHERE id='job:unknown'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(unknown_job, ("unknown".into(), Some(vec![11, 12]), None));
        assert!(
            migrated
                .connection()
                .execute(
                    "UPDATE local_native_gate_jobs SET state='unknown' WHERE id='job:legacy'",
                    [],
                )
                .is_err()
        );
        let root_fk_target: String = migrated
            .read_connection()
            .query_row(
                "SELECT \"table\" FROM pragma_foreign_key_list('local_native_gate_roots')
                 WHERE \"from\"='job'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(root_fk_target, "local_native_gate_jobs");
        let wave_index_unique: i64 = migrated
            .read_connection()
            .query_row(
                "SELECT \"unique\" FROM pragma_index_list('local_native_gate_jobs')
                 WHERE name='local_native_gate_jobs_by_wave'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(wave_index_unique, 0);
        let violations: i64 = migrated
            .read_connection()
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
        migrated
            .connection()
            .execute(
                "INSERT INTO local_native_gate_jobs
                     (id,wave,target,revision,epoch,body,state)
                 VALUES ('job:new-spec','wave','target','revision','epoch',X'07','prepared')",
                [],
            )
            .unwrap();
        drop(migrated);

        let mut reopened = open(host.path(), &[]).unwrap();
        let jobs: i64 = reopened
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_native_gate_jobs WHERE wave='wave'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(jobs, 2);
        let unknown_job: (String, Option<Vec<u8>>, Option<i64>) = reopened
            .read_connection()
            .query_row(
                "SELECT state,observation,roots_released_ms FROM local_native_gate_jobs
                 WHERE id='job:unknown'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(unknown_job, ("unknown".into(), Some(vec![11, 12]), None));
        assert!(
            reopened
                .connection()
                .execute(
                    "UPDATE local_native_gate_jobs SET state='unknown' WHERE id='job:legacy'",
                    [],
                )
                .is_err()
        );
        let violations: i64 = reopened
            .read_connection()
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn schema_28_result_references_are_paired_immutable_and_fixture_downgrade_refuses_data() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute_batch(
                "INSERT INTO local_targets (target, issuer) VALUES ('target', 'issuer');
                 INSERT INTO local_target_revisions (revision, target, body)
                     VALUES ('revision', 'target', X'01');
                 INSERT INTO local_waves
                     (wave, target, revision, sequence, body, phase,
                      candidate_snapshot, candidate_commit,
                      resolution_request_record_id, resolution_request_object)
                     VALUES ('wave', 'target', 'revision', 1, X'02', 'verifying',
                             'snapshot:1', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                             'request:1', '1111111111111111111111111111111111111111111111111111111111111111');",
            )
            .unwrap();
        assert!(
            store
                .connection()
                .execute(
                    "UPDATE local_waves SET resolution_result_record_id='result' WHERE wave='wave'",
                    [],
                )
                .is_err()
        );
        assert!(store
            .connection()
            .execute(
                "UPDATE local_waves
                 SET resolution_request_record_id=NULL,
                     resolution_request_object=NULL,
                     resolution_result_record_id='result',
                     resolution_result_object='2222222222222222222222222222222222222222222222222222222222222222'
                 WHERE wave='wave'",
                [],
            )
            .is_err());
        store
            .connection()
            .execute(
                "UPDATE local_waves
                 SET resolution_result_record_id='result:1',
                     resolution_result_object='2222222222222222222222222222222222222222222222222222222222222222'
                 WHERE wave='wave'",
                [],
            )
            .unwrap();
        for statement in [
            "UPDATE local_waves SET resolution_result_record_id=NULL, resolution_result_object=NULL WHERE wave='wave'",
            "UPDATE local_waves SET resolution_result_record_id='result:2' WHERE wave='wave'",
            "UPDATE local_waves SET resolution_request_record_id='request:2' WHERE wave='wave'",
            "UPDATE local_waves SET candidate_snapshot='snapshot:2' WHERE wave='wave'",
        ] {
            assert!(
                store.connection().execute(statement, []).is_err(),
                "attached result and its request binding are immutable"
            );
        }

        let downgrade = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop_resolution_schema_28_for_legacy_fixture(store.connection())
        }));
        assert!(
            downgrade.is_err(),
            "fixture downgrade must refuse linked results"
        );
        let preserved: (Option<String>, Option<String>) = store
            .read_connection()
            .query_row(
                "SELECT resolution_result_record_id,resolution_result_object
                 FROM local_waves WHERE wave='wave'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                Some("result:1".into()),
                Some("2222222222222222222222222222222222222222222222222222222222222222".into()),
            )
        );
        assert!(
            fixture_column_exists(
                store.connection(),
                "local_waves",
                "resolution_result_record_id"
            )
            .unwrap()
        );
        let result_trigger_count: i64 = store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type='trigger' AND name='local_waves_resolution_result_pair_update'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(result_trigger_count, 1);
    }

    #[test]
    fn schema_27_preserves_unsettled_legacy_attempts_as_unknown() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        drop_resolution_schema_27_for_legacy_fixture(store.connection()).unwrap();
        store
            .connection()
            .execute(
                "UPDATE meta SET value='26'
                 WHERE key IN ('schema_version','min_compatible_schema')",
                [],
            )
            .unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO resolution_attempts
                 (decision_key,kind,members,paths,request_record_id,resolver,outcome,charged_ms)
                 VALUES('legacy-decision','conflict','member','path','req:legacy',
                        'legacy-resolver',NULL,1)",
                [],
            )
            .unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO resolution_attempts
                 (decision_key,kind,members,paths,request_record_id,resolver,outcome,charged_ms)
                 VALUES('legacy-terminal','conflict','member','path','req:terminal',
                        'legacy-resolver','resolved',2)",
                [],
            )
            .unwrap();
        let stale_writer_path = store.project_dir().join("state.db");
        drop(store);
        let stale_writer = rusqlite::Connection::open(stale_writer_path).unwrap();
        let stale_insert = "INSERT INTO resolution_attempts
             (decision_key,kind,members,paths,request_record_id,resolver,charged_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)";
        drop(stale_writer.prepare_cached(stale_insert).unwrap());

        let mut migrated = open(host.path(), &[]).unwrap();
        let (state, outcome): (String, Option<String>) = migrated
            .read_connection()
            .query_row(
                "SELECT async_state,outcome FROM resolution_attempts
                 WHERE decision_key='legacy-decision'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, "outcome_unknown");
        assert_eq!(outcome, None);
        let (terminal_state, terminal_outcome): (String, Option<String>) = migrated
            .read_connection()
            .query_row(
                "SELECT async_state,outcome FROM resolution_attempts
                 WHERE decision_key='legacy-terminal'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(terminal_state, "settled");
        assert_eq!(terminal_outcome.as_deref(), Some("resolved"));
        assert_eq!(
            migrated.schema_version(),
            COLLABORATION_STATE_SCHEMA_VERSION
        );

        let inserted_v27 = migrated
            .connection()
            .execute(
                "INSERT INTO resolution_attempts
                 (decision_key,kind,members,paths,request_record_id,resolver,charged_ms,
                  async_token,client_key,session_label,attempt_number,request_sha256,input_sha256,
                  input_manifest_sha256,dispatch_limits,async_state)
                 VALUES('new-async','conflict','member','path','req:new','external-session-label',
                        3,'attempt:new','client:new','session:new',1,?1,?1,?1,
                        'v1:1024:8:1024:4096:1024','exported')",
                rusqlite::params!["0".repeat(64)],
            )
            .unwrap();
        assert_eq!(inserted_v27, 1);

        let first_response = "2".repeat(64);
        let substituted_response = "3".repeat(64);
        migrated
            .connection()
            .execute(
                "UPDATE resolution_attempts SET async_state='dispatching'
                 WHERE async_token='attempt:new'",
                [],
            )
            .unwrap();
        migrated
            .connection()
            .execute(
                "UPDATE resolution_attempts
                 SET async_state='importing',response_sha256=?1
                 WHERE async_token='attempt:new'",
                [&first_response],
            )
            .unwrap();
        assert!(
            migrated
                .connection()
                .execute(
                    "UPDATE resolution_attempts
                     SET async_state='settled',outcome='resolved',response_sha256=?1
                     WHERE async_token='attempt:new'",
                    [&substituted_response],
                )
                .is_err(),
            "settlement cannot replace the response digest fixed at import"
        );
        let bound_response: (String, String, Option<String>) = migrated
            .read_connection()
            .query_row(
                "SELECT async_state,response_sha256,outcome FROM resolution_attempts
                 WHERE async_token='attempt:new'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            bound_response,
            ("importing".into(), first_response, None),
            "rejected digest substitution leaves the bound import untouched"
        );
        assert!(
            migrated
                .connection()
                .execute(
                    "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,request_record_id,resolver,charged_ms,
                      async_token,client_key,session_label,attempt_number,request_sha256,input_sha256,
                      input_manifest_sha256,dispatch_limits,async_state)
                     VALUES('direct-dispatch','conflict','member','path','req:new',
                            'external-session-label',4,'attempt:direct','client:direct','session:new',
                            2,?1,?1,?1,'v1:1024:8:1024:4096:1024','dispatching')",
                    rusqlite::params!["1".repeat(64)],
                )
                .is_err()
        );

        assert!(
            stale_writer
                .prepare_cached(stale_insert)
                .unwrap()
                .execute(rusqlite::params![
                    "stale-writer",
                    "conflict",
                    "member",
                    "path",
                    "req:stale",
                    "old",
                    2
                ])
                .is_err()
        );
        assert!(
            stale_writer
                .execute(
                    "UPDATE resolution_attempts SET outcome='resolved'
                 WHERE decision_key='legacy-decision'",
                    [],
                )
                .is_err()
        );
        assert!(
            stale_writer
                .execute(
                    "DELETE FROM resolution_attempts WHERE decision_key='legacy-decision'",
                    [],
                )
                .is_err()
        );
        assert!(
            stale_writer
                .execute(
                    "UPDATE resolution_attempts SET outcome='unresolved'
                     WHERE decision_key='legacy-terminal'",
                    [],
                )
                .is_err()
        );
        assert!(
            stale_writer
                .execute(
                    "UPDATE resolution_attempts SET outcome='resolved'
                     WHERE decision_key='new-async'",
                    [],
                )
                .is_err()
        );
        let final_legacy: (String, Option<String>) = migrated
            .read_connection()
            .query_row(
                "SELECT async_state,outcome FROM resolution_attempts
                 WHERE decision_key='legacy-decision'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(final_legacy, ("outcome_unknown".into(), None));
    }

    /// Inspection opens read-only: it reports a store that needs migration
    /// without migrating it, refuses a newer floor and a foreign project, and
    /// leaves every stored byte as it was.
    #[test]
    fn inspection_reads_without_migrating_or_writing() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path(), &[]).unwrap();
        drop_resolution_schema_27_for_legacy_fixture(store.connection()).unwrap();
        crate::collaboration_sensitive::drop_sensitive_response_tables_for_legacy_fixture(
            store.connection(),
        )
        .unwrap();
        store
            .connection()
            .execute_batch(
                "DROP TABLE IF EXISTS reclaimed_contribution_revisions; DROP TABLE IF EXISTS contribution_revision_identity_bases; DROP TABLE IF EXISTS contribution_revision_heads; DROP TABLE IF EXISTS contribution_revisions; DROP TABLE IF EXISTS local_logical_contributions; DROP TABLE IF EXISTS local_project_associations; DROP TABLE IF EXISTS local_project_file_ids; DROP TABLE IF EXISTS local_project_bindings; DROP INDEX IF EXISTS capture_receipts_operation_lineage; DROP TABLE IF EXISTS contribution_briefs; DROP TABLE IF EXISTS local_capture_notice_outcomes; DROP TABLE IF EXISTS local_capture_notices; DROP TABLE local_native_gate_roots; DROP TABLE local_native_gate_jobs; DROP TABLE local_import_rehearsals; DROP TABLE local_imported_records; DROP TABLE local_imported_sources; DROP TABLE local_imports; DROP TABLE local_adoption_receipts; DROP TABLE local_agent_dispatches; DROP TABLE local_agent_reconciliations; DROP TABLE local_handoffs; DROP TABLE local_agent_sessions; DROP TABLE local_exchange_messages; DROP TABLE local_exchange_deliveries; DROP TABLE local_exchange_streams; DROP TABLE local_exchange_events; DROP TABLE local_exchange_projection; DROP TABLE local_exchange_observations; DROP TABLE local_exchange_bindings; DROP TRIGGER outbox_capture_insert; DROP TRIGGER outbox_capture_update; DROP TRIGGER outbox_capture_delete; DROP TABLE local_generation_roots; DROP TABLE local_generation_receipts; DROP TABLE local_generations; DROP TABLE local_acceptance_qualifications; DROP TABLE local_acceptance_receipts; DROP TABLE local_acceptance_bindings; DROP TABLE local_source_transport_receipts; DROP TABLE local_source_transports; DROP TABLE local_verification_evidence; DROP TABLE local_verifier_producers; DROP TABLE local_authority_state; DROP TABLE local_wave_arrivals;
                 DROP TABLE local_waves;
                 UPDATE meta SET value = '2' WHERE key = 'schema_version';",
            )
            .unwrap();
        let project_dir = store.project_dir().to_path_buf();
        drop(store);
        let database = project_dir.join("state.db");
        let before = std::fs::read(&database).unwrap();

        let snapshot = inspect_at(project_dir.clone(), &key("proj-a")).unwrap();
        assert_eq!(snapshot.schema_version, 2);
        assert!(snapshot.needs_migration);
        assert!(!snapshot.has_table("no_such_table"));
        assert!(snapshot.has_table("meta"));
        drop(snapshot);
        assert_eq!(
            std::fs::read(&database).unwrap(),
            before,
            "inspection wrote"
        );

        let error = inspect_at(project_dir.clone(), &key("proj-b")).unwrap_err();
        assert_eq!(error.code(), "project_mismatch", "{error}");

        let mut store = open(host.path(), &[]).unwrap();
        store
            .connection()
            .execute(
                "UPDATE meta SET value = '999' WHERE key = 'min_compatible_schema'",
                [],
            )
            .unwrap();
        drop(store);
        let error = inspect_at(project_dir, &key("proj-a")).unwrap_err();
        assert_eq!(error.code(), "schema_too_new", "{error}");
    }

    const CRASH_CHILD: &str = "AETHYME_COLLABORATION_CRASH_CHILD";

    /// Run only as the child of the crash test: commit numbered rows, one per
    /// transaction, and report each after its commit returned.
    #[test]
    #[ignore = "child process of a_killed_writer_loses_no_acknowledged_commit"]
    fn crash_child_commits_until_killed() {
        let Some(host) = std::env::var_os(CRASH_CHILD) else {
            return;
        };
        let mut store = open(Path::new(&host), &[]).unwrap();
        let connection = store.connection();
        connection
            .execute_batch("CREATE TABLE probe (n INTEGER PRIMARY KEY, pad BLOB NOT NULL) STRICT")
            .unwrap();
        let stdout = std::io::stdout();
        for n in 1_i64.. {
            connection
                .execute(
                    "INSERT INTO probe (n, pad) VALUES (?1, zeroblob(4096))",
                    [n],
                )
                .unwrap();
            let mut out = stdout.lock();
            std::io::Write::write_all(&mut out, format!("committed {n}\n").as_bytes()).unwrap();
            std::io::Write::flush(&mut out).unwrap();
        }
    }

    /// T08 at the state layer: a writer killed between and during commits
    /// leaves an intact database holding every commit it acknowledged, and
    /// nothing out of order. (Power loss is a documented assumption, not
    /// something a test can produce.)
    #[test]
    fn a_killed_writer_loses_no_acknowledged_commit() {
        let host = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "collaboration_state::tests::crash_child_commits_until_killed",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CRASH_CHILD, host.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut acknowledged = 0_i64;
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            if let Some(n) = line.unwrap().strip_prefix("committed ") {
                acknowledged = n.parse().unwrap();
                if acknowledged >= 300 {
                    break;
                }
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            acknowledged >= 300,
            "the child stopped early at {acknowledged}"
        );

        let store = open(host.path(), &[]).unwrap();
        let integrity: String = store
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let (count, max): (i64, i64) = store
            .connection
            .query_row("SELECT count(*), max(n) FROM probe", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert!(
            max >= acknowledged,
            "lost acknowledged commits: {max} < {acknowledged}"
        );
        assert_eq!(count, max, "commits are contiguous");
    }
}

//! Bounded host-state journal for shared preparation-cache rotation debt.
//!
//! The journal lives beside the captured host-resource database, outside the
//! disposable cache tree. Its row makes a rotation discoverable if the cache
//! filesystem disappears or is replaced after publication. The in-cache
//! witness remains the authority for deleting the retired tree.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "preparation_rotation_journal/completion_removal.rs"]
mod completion_removal;
#[path = "preparation_rotation_journal/connections.rs"]
mod connections;
#[path = "preparation_rotation_journal/debt_volume.rs"]
mod debt_volume;
#[path = "preparation_rotation_journal/debt_volume_removal.rs"]
mod debt_volume_removal;
#[path = "preparation_rotation_journal/debt_volume_types.rs"]
mod debt_volume_types;
#[path = "preparation_rotation_journal/errors.rs"]
mod errors;
#[path = "preparation_rotation_journal/file_checks.rs"]
mod file_checks;
#[path = "preparation_rotation_journal/fresh_store.rs"]
mod fresh_store;
#[path = "preparation_rotation_journal/input_checks.rs"]
mod input_checks;
#[path = "preparation_rotation_journal/laps.rs"]
mod laps;
#[path = "preparation_rotation_journal/limits.rs"]
mod limits;
#[path = "preparation_rotation_journal/loading.rs"]
mod loading;
#[path = "preparation_rotation_journal/page_reading.rs"]
mod page_reading;
#[path = "preparation_rotation_journal/probing.rs"]
mod probing;
#[path = "preparation_rotation_journal/publishing.rs"]
mod publishing;
#[path = "preparation_rotation_journal/records.rs"]
mod records;
#[path = "preparation_rotation_journal/root_rows.rs"]
mod root_rows;
#[path = "preparation_rotation_journal/root_rows_checks.rs"]
mod root_rows_checks;
#[path = "preparation_rotation_journal/root_volume.rs"]
mod root_volume;
#[path = "preparation_rotation_journal/schema.rs"]
mod schema;
#[path = "preparation_rotation_journal/sidecar_checks.rs"]
mod sidecar_checks;
#[path = "preparation_rotation_journal/state_checks.rs"]
mod state_checks;
#[path = "preparation_rotation_journal/volume_keys.rs"]
mod volume_keys;

pub(crate) use completion_removal::complete_verified;
use connections::{open_reader, open_writer};
pub(crate) use debt_volume::{bind_debt_volume, debt_volume_binding};
#[cfg(test)]
use debt_volume::{count_evicted_bindings, insert_debt_volume};
pub(crate) use debt_volume_removal::forget_debt_volume;
use debt_volume_removal::prune_unprotected_volume_keys;
pub(crate) use debt_volume_types::DebtVolumeBinding;
use debt_volume_types::{
    DEBT_VOLUME_TABLE, MAX_DEBT_VOLUME_ROWS, MAX_PROTECTED_VOLUME_KEYS, MAX_VOLUME_KEYS_PER_ROOT,
    VOLUME_KEY_TABLE,
};
use errors::{invalid_data, invalid_input, sqlite_error, valid_repository};
use file_checks::{
    effective_uid, tighten_database_permissions, validate_existing_file, validate_parent,
};
pub(crate) use fresh_store::record_fresh_store_identity;
use input_checks::{root_path_bytes, validate_inputs, validate_repository, validate_root};
pub(crate) use laps::{acknowledge_lap, begin_lap, mark_lap_incomplete, next_page};
use limits::{check_database_size, now_ms};
pub(crate) use loading::{load, load_record};
use page_reading::next_page_inner;
pub(crate) use probing::probe;
pub(crate) use publishing::{path_for_resource_db, publish, publish_legacy};
use records::RotationRootRow;
pub(crate) use records::{JournalDebt, JournalPage, JournalProbe, LoadedDebt};
use root_rows::ensure_root;
pub(crate) use root_rows_checks::has_rows_at_or_below_root;
use root_rows_checks::{root_has_debt_rows, root_state_is_clean};
pub(crate) use root_volume::{ROOT_VOLUME_OBSERVED, bind_root_volume, root_volume_state};
use schema::{ensure_schema, ensure_writer_schema, validate_schema_before_writer};
#[cfg(test)]
use sidecar_checks::sidecar_path;
use sidecar_checks::{has_rollback_journal, validate_sqlite_sidecars};
use state_checks::{table_exists, validate_lap_state, validate_root_row, validate_rotation_state};
pub(crate) use volume_keys::{record_volume_key, volume_keys};

const SCHEMA_VERSION: i64 = 3;

const MAX_RECORD_BYTES: usize = 8 * 1024;

const MAX_ROOT_BYTES: usize = 4 * 1024;

const MAX_ROOT_IDENTITY_BYTES: usize = 512;

const MAX_DEBT_ROWS: i64 = 128;

const MAX_ROOT_ROWS: i64 = 32;

const MAX_PAGE_ROWS: i64 = 32;

const MAX_PAGE_COUNT: i64 = 512;

const MAX_DATABASE_BYTES: u64 = 2 * 1024 * 1024;

const MAX_ROLLBACK_JOURNAL_BYTES: u64 = 2 * MAX_DATABASE_BYTES;

const BUSY_TIMEOUT: Duration = Duration::from_millis(150);

const LAP_IDLE: i64 = 0;

const LAP_ACTIVE: i64 = 1;

const LAP_EXHAUSTED: i64 = 2;

#[cfg(test)]
fn next_page_with_limit(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    page_rows: i64,
) -> io::Result<JournalPage> {
    next_page_inner(resource_db, cache_root, root_identity, page_rows)
}

/// Remove a row only after the caller has completed the pinned filesystem
/// transition and removed the in-cache witness. If a crash occurs first, the
/// external row remains discoverable and the next pass revalidates it.
#[cfg(test)]
fn complete(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    expected_payload: &[u8],
) -> io::Result<()> {
    let record = load_record(resource_db, cache_root, root_identity, repository)?
        .ok_or_else(|| invalid_data("rotation debt row is absent before completion"))?;
    let fresh_identity = record
        .fresh_store_identity
        .ok_or_else(|| invalid_data("rotation debt has no fresh-store identity"))?;
    complete_verified(
        resource_db,
        cache_root,
        root_identity,
        repository,
        expected_payload,
        &fresh_identity,
    )
}

/// Test support: write a debt binding without the journaled-payload check,
/// as a binding left by an earlier debt of the same repository looks.
#[cfg(test)]
pub(crate) fn insert_debt_volume_for_test(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root_identity: &[u8],
    volume_uuid: [u8; 16],
) -> io::Result<bool> {
    let root = root_path_bytes(cache_root)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let (written, evicted) = insert_debt_volume(
        &transaction,
        root,
        repository,
        &Sha256::digest(payload),
        root_identity,
        volume_uuid,
        ROOT_VOLUME_OBSERVED,
    )?;
    transaction.commit().map_err(sqlite_error)?;
    count_evicted_bindings(evicted);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const ROOT_IDENTITY: &[u8] = b"root-identity-one";
    const REPOSITORY_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REPOSITORY_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const REPOSITORY_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const REPOSITORY_D: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    const TEST_FRESH_IDENTITY: &[u8] = b"fixture-fresh-store-identity";

    struct Fixture {
        _directory: TempDir,
        resource_db: PathBuf,
        cache_root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let fixture_root = directory.path().canonicalize().unwrap();
            let resource_db = fixture_root.join("host-resources.db");
            let cache_root = fixture_root.join("preparation-cache");
            std::fs::create_dir(&cache_root).unwrap();
            Self {
                _directory: directory,
                resource_db,
                cache_root,
            }
        }

        fn publish(&self, repository: &str, payload: &[u8]) {
            publish(
                &self.resource_db,
                &self.cache_root,
                ROOT_IDENTITY,
                repository,
                payload,
            )
            .unwrap();
            record_fresh_store_identity(
                &self.resource_db,
                &self.cache_root,
                ROOT_IDENTITY,
                repository,
                payload,
                TEST_FRESH_IDENTITY,
            )
            .unwrap();
        }

        fn finish_empty_lap_after_completion(&self, repository: &str, payload: &[u8]) {
            complete_verified(
                &self.resource_db,
                &self.cache_root,
                ROOT_IDENTITY,
                repository,
                payload,
                TEST_FRESH_IDENTITY,
            )
            .unwrap();
            let generation = begin_lap(&self.resource_db, &self.cache_root, ROOT_IDENTITY).unwrap();
            let page = next_page(&self.resource_db, &self.cache_root, ROOT_IDENTITY).unwrap();
            assert_eq!(page.generation, generation);
            assert!(page.entries.is_empty());
            assert!(page.lap_exhausted);
            acknowledge_lap(
                &self.resource_db,
                &self.cache_root,
                ROOT_IDENTITY,
                generation,
            )
            .unwrap();
        }
    }

    #[test]
    fn orphan_debt_without_root_record_is_unknown_and_load_refuses_without_mutation() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let root = fixture.cache_root.as_os_str().as_bytes();

        // Simulate a malformed database created with foreign-key enforcement
        // disabled. The child row remains, while its root row is absent.
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
            .execute(
                "DELETE FROM rotation_root WHERE root_path=?1",
                params![root],
            )
            .unwrap();
        let orphan_count: i64 = connection
            .query_row(
                "SELECT count(*) FROM rotation_debt WHERE root_path=?1",
                params![root],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(orphan_count, 1);
        drop(connection);

        let original = std::fs::read(&path).unwrap();
        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(ROOT_IDENTITY)
            )
            .unwrap(),
            Some(JournalProbe::Unknown)
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);

        assert!(
            load(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(
            publish(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_B,
                b"new-debt",
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn first_recovery_with_an_absent_cache_root_is_a_noop_without_creating_state() {
        let fixture = Fixture::new();
        std::fs::remove_dir(&fixture.cache_root).unwrap();

        let result = crate::preparation::shared_cache_budget_at_with_resource_db(
            None,
            &fixture.cache_root,
            &fixture.resource_db,
            REPOSITORY_A,
            "test-digest",
        )
        .unwrap();

        assert!(result.is_none());
        assert!(!fixture.cache_root.exists());
        assert!(!path_for_resource_db(&fixture.resource_db).unwrap().exists());
    }

    #[test]
    fn missing_cache_root_with_a_published_debt_remains_unknown_and_untouched() {
        let fixture = Fixture::new();
        let store = fixture.cache_root.join(REPOSITORY_A);
        std::fs::create_dir(&store).unwrap();
        std::fs::write(store.join("payload"), b"must remain pending").unwrap();
        let root_identity =
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&fixture.cache_root)
                .unwrap();
        let debt = crate::preparation::rotation_debt::RotationDebt::new(
            REPOSITORY_A,
            &crate::preparation::rotation_debt::new_transaction_id(),
            root_identity.clone(),
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        let payload = crate::preparation::rotation_debt::encode(&debt).unwrap();
        publish(
            &fixture.resource_db,
            &fixture.cache_root,
            &root_identity.encode().unwrap(),
            REPOSITORY_A,
            &payload,
        )
        .unwrap();
        let moved_root = fixture
            .cache_root
            .parent()
            .unwrap()
            .join("cache-root-with-pending-debt");
        std::fs::rename(&fixture.cache_root, &moved_root).unwrap();

        let result = crate::preparation::rotation_debt::recover_with_journal(
            &fixture.cache_root,
            &fixture.resource_db,
            REPOSITORY_A,
            std::time::Instant::now() + Duration::from_secs(1),
        );

        assert!(result.is_err());
        assert!(!fixture.cache_root.exists());
        assert_eq!(
            std::fs::read(moved_root.join(REPOSITORY_A).join("payload")).unwrap(),
            b"must remain pending"
        );
        assert_eq!(
            probe(&fixture.resource_db, &fixture.cache_root, None).unwrap(),
            Some(JournalProbe::Unknown)
        );
    }

    #[test]
    fn publish_is_atomic_idempotent_and_discoverable_after_reopen() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        fixture.publish(REPOSITORY_A, b"debt-a");

        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(ROOT_IDENTITY)
            )
            .unwrap(),
            Some(JournalProbe::Pending)
        );
        assert_eq!(
            load(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A
            )
            .unwrap(),
            Some(b"debt-a".to_vec())
        );
        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let page = next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert_eq!(page.generation, 1);
        assert_eq!(page.entries.len(), 1);
        assert!(!page.lap_exhausted);
    }

    #[test]
    fn v2_writer_migration_preserves_rows_and_is_idempotent() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new();
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let root = fixture.cache_root.as_os_str().as_bytes();
        let payload = b"legacy-v2-debt";
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE rotation_root(
                        root_path BLOB PRIMARY KEY NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
                        root_identity BLOB NOT NULL CHECK(length(root_identity) BETWEEN 1 AND 512),
                        generation INTEGER NOT NULL CHECK(generation >= 0),
                        completed_generation INTEGER NOT NULL CHECK(completed_generation >= 0 AND completed_generation <= generation),
                        lap_generation INTEGER NOT NULL CHECK(lap_generation >= 0 AND lap_generation <= generation),
                        cursor BLOB,
                        lap_incomplete INTEGER NOT NULL CHECK(lap_incomplete IN (0,1)),
                        lap_state INTEGER NOT NULL CHECK(lap_state IN (0,1,2))
                     ) WITHOUT ROWID;
                     CREATE TABLE rotation_debt(
                        root_path BLOB NOT NULL REFERENCES rotation_root(root_path) ON DELETE CASCADE,
                        repository TEXT NOT NULL CHECK(length(repository)=64),
                        payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 8192),
                        PRIMARY KEY(root_path, repository)
                     ) WITHOUT ROWID;
                     PRAGMA user_version=2;",
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO rotation_root(root_path, root_identity, generation, \
                        completed_generation, lap_generation, cursor, lap_incomplete, lap_state) \
                     VALUES (?1, ?2, 2, 1, 2, NULL, 0, ?3)",
                    params![root, ROOT_IDENTITY, LAP_IDLE],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO rotation_debt(root_path, repository, payload) VALUES (?1, ?2, ?3)",
                    params![root, REPOSITORY_A, payload],
                )
                .unwrap();
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let before = load_record(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
        )
        .unwrap()
        .expect("v2 row must remain readable before a writer migrates it");
        assert_eq!(before.payload, payload);
        assert_eq!(before.protocol_version, 2);
        assert_eq!(before.fresh_store_identity, None);

        record_fresh_store_identity(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
            payload,
            TEST_FRESH_IDENTITY,
        )
        .unwrap();
        record_fresh_store_identity(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
            payload,
            TEST_FRESH_IDENTITY,
        )
        .unwrap();

        let migrated = load_record(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
        )
        .unwrap()
        .expect("the migrated row remains discoverable");
        assert_eq!(migrated.payload, payload);
        assert_eq!(migrated.protocol_version, 2);
        assert_eq!(
            migrated.fresh_store_identity.as_deref(),
            Some(TEST_FRESH_IDENTITY)
        );
        let connection = open_reader(&path).unwrap().unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let state: (i64, i64, i64) = connection
            .query_row(
                "SELECT generation, completed_generation, lap_generation \
                 FROM rotation_root WHERE root_path=?1",
                params![root],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(state, (2, 1, 2));
        drop(connection);

        assert!(
            record_fresh_store_identity(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A,
                payload,
                b"different-fresh-identity",
            )
            .is_err()
        );
        let after_conflict = load_record(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
        )
        .unwrap()
        .unwrap();
        assert_eq!(after_conflict.payload, payload);
        assert_eq!(
            after_conflict.fresh_store_identity.as_deref(),
            Some(TEST_FRESH_IDENTITY)
        );
    }

    #[test]
    fn cursor_advances_before_recovery_and_rotates_fairly_after_an_incomplete_lap() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"a");
        fixture.publish(REPOSITORY_B, b"b");
        fixture.publish(REPOSITORY_C, b"c");
        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();

        let first =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 2)
                .unwrap();
        assert_eq!(
            first
                .entries
                .iter()
                .map(|entry| entry.repository.as_deref())
                .collect::<Vec<_>>(),
            vec![Some(REPOSITORY_A), Some(REPOSITORY_B)]
        );
        mark_lap_incomplete(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let second =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 2)
                .unwrap();
        assert_eq!(second.entries[0].repository.as_deref(), Some(REPOSITORY_C));
        assert!(!second.lap_exhausted);
        let wrapped =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 2)
                .unwrap();
        assert!(wrapped.entries.is_empty());
        assert!(wrapped.lap_exhausted);
        assert!(
            acknowledge_lap(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                wrapped.generation,
            )
            .is_err()
        );
        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let retry =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 2)
                .unwrap();
        assert_eq!(retry.entries[0].repository.as_deref(), Some(REPOSITORY_A));
    }

    #[test]
    fn fresh_inventory_resumes_cursor_but_only_success_acknowledges_completion() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"a");
        fixture.publish(REPOSITORY_B, b"b");
        let first_generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let first =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                .unwrap();
        assert_eq!(first.entries[0].repository.as_deref(), Some(REPOSITORY_A));
        mark_lap_incomplete(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();

        let low_key = format!("{:064x}", 0);
        fixture.publish(&low_key, b"new-low-key");
        let resumed_generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert_eq!(resumed_generation, first_generation + 1);
        let resumed =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                .unwrap();
        assert_eq!(resumed.entries[0].repository.as_deref(), Some(REPOSITORY_B));
        let end = next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
            .unwrap();
        assert!(end.lap_exhausted);
        assert!(
            acknowledge_lap(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                resumed_generation,
            )
            .is_err()
        );

        let retry_generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let retry =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                .unwrap();
        assert_eq!(
            retry.entries[0].repository.as_deref(),
            Some(low_key.as_str())
        );
        complete(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            &low_key,
            b"new-low-key",
        )
        .unwrap();
        complete(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
            b"a",
        )
        .unwrap();
        complete(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_B,
            b"b",
        )
        .unwrap();
        let end = next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
            .unwrap();
        assert!(end.lap_exhausted);
        acknowledge_lap(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            retry_generation,
        )
        .unwrap();
        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(ROOT_IDENTITY)
            )
            .unwrap(),
            Some(JournalProbe::NoDebt)
        );
    }

    #[test]
    fn publication_after_exhaustion_prevents_acknowledging_the_old_generation() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"a");
        let first_generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let page = next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        complete(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
            b"a",
        )
        .unwrap();
        assert!(
            next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY)
                .unwrap()
                .lap_exhausted
        );

        fixture.publish(REPOSITORY_B, b"b");
        assert!(
            acknowledge_lap(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                first_generation,
            )
            .is_err()
        );
        let second_generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert_eq!(second_generation, first_generation + 1);
        let pending = next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert_eq!(pending.entries[0].repository.as_deref(), Some(REPOSITORY_B));
        assert!(!page.lap_exhausted);
    }

    #[test]
    fn repeated_low_key_publications_do_not_starve_later_repositories() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"a");
        fixture.publish(REPOSITORY_B, b"b");
        fixture.publish(REPOSITORY_C, b"c");
        fixture.publish(REPOSITORY_D, b"d");
        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();

        let first =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                .unwrap();
        assert_eq!(first.entries[0].repository.as_deref(), Some(REPOSITORY_A));

        for (low_key, expected) in [
            (format!("{:064x}", 0), REPOSITORY_B),
            (format!("{:064x}", 1), REPOSITORY_C),
            (format!("{:064x}", 2), REPOSITORY_D),
        ] {
            fixture.publish(&low_key, b"new-low-key");
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
            let page =
                next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                    .unwrap();
            assert_eq!(page.entries[0].repository.as_deref(), Some(expected));
            assert!(!page.lap_exhausted);

            let connection =
                Connection::open(path_for_resource_db(&fixture.resource_db).unwrap()).unwrap();
            let (lap_generation, cursor, incomplete): (i64, Vec<u8>, i64) = connection
                .query_row(
                    "SELECT lap_generation, cursor, lap_incomplete FROM rotation_root \
                     WHERE root_path=?1",
                    params![fixture.cache_root.as_os_str().as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(lap_generation, 4);
            assert_eq!(cursor, expected.as_bytes());
            assert_eq!(incomplete, 1);
        }

        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let end = next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
            .unwrap();
        assert!(end.entries.is_empty());
        assert!(end.lap_exhausted);
        assert!(
            acknowledge_lap(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                end.generation,
            )
            .is_err()
        );

        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let next_lap =
            next_page_with_limit(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1)
                .unwrap();
        assert_eq!(next_lap.entries[0].repository, Some(format!("{:064x}", 0)));
    }

    #[test]
    fn writers_refuse_a_compatible_future_schema_without_mutating_rows() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(connection);

        assert!(
            publish(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_B,
                b"debt-b"
            )
            .is_err()
        );
        assert!(begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).is_err());
        assert!(next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).is_err());
        assert!(
            acknowledge_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY, 1,).is_err()
        );
        assert!(
            mark_lap_incomplete(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).is_err()
        );
        assert!(
            complete(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A,
                b"debt-a"
            )
            .is_err()
        );

        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let (generation, debt_count, payload): (i64, i64, Vec<u8>) = connection
            .query_row(
                "SELECT generation, \
                    (SELECT count(*) FROM rotation_debt), \
                    (SELECT payload FROM rotation_debt WHERE repository=?1) \
                 FROM rotation_root WHERE root_path=?2",
                params![REPOSITORY_A, fixture.cache_root.as_os_str().as_bytes()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION + 1);
        assert_eq!(generation, 1);
        assert_eq!(debt_count, 1);
        assert_eq!(payload, b"debt-a");
    }

    #[test]
    fn future_schema_refusal_preserves_database_bytes_and_permissions() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(connection);
        let original = std::fs::read(&path).unwrap();
        let original_mode = std::fs::metadata(&path).unwrap().mode() & 0o777;

        assert!(
            publish(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_B,
                b"debt-b"
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            std::fs::metadata(&path).unwrap().mode() & 0o777,
            original_mode
        );
    }

    #[test]
    fn wal_database_and_sidecar_are_refused_without_mutation() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        let mode: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert!(mode.eq_ignore_ascii_case("wal"));
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        connection
            .execute(
                "UPDATE rotation_root SET generation=generation+1 WHERE root_path=?1",
                params![fixture.cache_root.as_os_str().as_bytes()],
            )
            .unwrap();
        let wal_path = sidecar_path(&path, "-wal");
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(!wal_bytes.is_empty());
        let main_bytes = std::fs::read(&path).unwrap();
        let original_mode = std::fs::metadata(&path).unwrap().mode() & 0o777;

        assert!(
            publish(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_B,
                b"debt-b"
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), main_bytes);
        assert_eq!(std::fs::read(&wal_path).unwrap(), wal_bytes);
        assert_eq!(
            std::fs::metadata(&path).unwrap().mode() & 0o777,
            original_mode
        );
        drop(connection);
    }

    #[test]
    fn oversized_rollback_sidecar_is_refused_without_mutation() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let rollback = sidecar_path(&path, "-journal");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&rollback)
            .unwrap();
        file.set_len(MAX_ROLLBACK_JOURNAL_BYTES + 1).unwrap();
        drop(file);
        let original = std::fs::read(&path).unwrap();

        assert!(begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            std::fs::metadata(&rollback).unwrap().len(),
            MAX_ROLLBACK_JOURNAL_BYTES + 1
        );
    }

    #[test]
    fn malformed_repository_rows_advance_the_cursor_without_starving_valid_debt() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"a");
        fixture.publish(REPOSITORY_B, b"b");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let mut connection = open_writer(&path).unwrap();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let root = fixture.cache_root.as_os_str().as_bytes();
        transaction
            .execute(
                "INSERT INTO rotation_debt(root_path, repository, payload, protocol_version, fresh_store_identity) VALUES (?1, ?2, ?3, 2, NULL)",
                params![root, "!".repeat(64), b"malformed".as_slice()],
            )
            .unwrap();
        transaction
            .execute(
                "UPDATE rotation_root SET generation=generation+1 WHERE root_path=?1",
                params![root],
            )
            .unwrap();
        transaction.commit().unwrap();

        begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        let page = next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert_eq!(page.entries[0].repository, None);
        assert!(
            page.entries[1..]
                .iter()
                .any(|entry| entry.repository.as_deref() == Some(REPOSITORY_A))
        );
        assert!(
            page.entries[1..]
                .iter()
                .any(|entry| entry.repository.as_deref() == Some(REPOSITORY_B))
        );
    }

    #[test]
    fn clean_replaced_root_is_no_debt_without_rewriting_the_journal() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        fixture.finish_empty_lap_after_completion(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let original = std::fs::read(&path).unwrap();

        assert_eq!(
            load_record(
                &fixture.resource_db,
                &fixture.cache_root,
                b"replacement-root",
                REPOSITORY_A,
            )
            .unwrap(),
            None
        );
        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(b"replacement-root"),
            )
            .unwrap(),
            Some(JournalProbe::NoDebt)
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn replaced_root_with_other_repository_debt_stays_unknown() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let original = std::fs::read(&path).unwrap();

        assert!(
            load_record(
                &fixture.resource_db,
                &fixture.cache_root,
                b"replacement-root",
                REPOSITORY_B,
            )
            .is_err()
        );
        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(b"replacement-root"),
            )
            .unwrap(),
            Some(JournalProbe::Unknown)
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn replaced_root_with_incomplete_empty_active_lap_stays_unknown() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        fixture.finish_empty_lap_after_completion(REPOSITORY_A, b"debt-a");
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let root = fixture.cache_root.as_os_str().as_bytes();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "UPDATE rotation_root SET lap_incomplete=1, lap_state=?2 WHERE root_path=?1",
                params![root, LAP_ACTIVE],
            )
            .unwrap();
        drop(connection);
        let original = std::fs::read(&path).unwrap();

        assert!(
            load_record(
                &fixture.resource_db,
                &fixture.cache_root,
                b"replacement-root",
                REPOSITORY_B,
            )
            .is_err()
        );
        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(b"replacement-root"),
            )
            .unwrap(),
            Some(JournalProbe::Unknown)
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn matching_root_allows_exact_repository_miss_with_other_debt() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");

        assert_eq!(
            load_record(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_B,
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn pending_journal_refuses_a_replaced_cache_root_identity() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");

        assert_eq!(
            probe(
                &fixture.resource_db,
                &fixture.cache_root,
                Some(b"replacement-root")
            )
            .unwrap(),
            Some(JournalProbe::Unknown)
        );
        assert!(
            load(
                &fixture.resource_db,
                &fixture.cache_root,
                b"replacement-root",
                REPOSITORY_A
            )
            .is_err()
        );
    }

    #[test]
    fn only_exact_completed_payload_can_remove_a_debt_row() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"debt-a");
        assert!(
            complete(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A,
                b"different"
            )
            .is_err()
        );
        let generation =
            begin_lap(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY).unwrap();
        assert!(
            !next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY)
                .unwrap()
                .lap_exhausted
        );
        complete(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            REPOSITORY_A,
            b"debt-a",
        )
        .unwrap();
        assert!(
            next_page(&fixture.resource_db, &fixture.cache_root, ROOT_IDENTITY)
                .unwrap()
                .lap_exhausted
        );
        acknowledge_lap(
            &fixture.resource_db,
            &fixture.cache_root,
            ROOT_IDENTITY,
            generation,
        )
        .unwrap();
        assert_eq!(
            load(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                REPOSITORY_A
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn row_and_database_bounds_fail_before_unbounded_growth() {
        let fixture = Fixture::new();
        for index in 0..MAX_DEBT_ROWS {
            let repository = format!("{index:064x}");
            fixture.publish(&repository, b"bounded");
        }
        assert!(
            publish(
                &fixture.resource_db,
                &fixture.cache_root,
                ROOT_IDENTITY,
                &format!("{:064x}", MAX_DEBT_ROWS),
                b"one too many"
            )
            .is_err()
        );
        assert!(check_database_size(&path_for_resource_db(&fixture.resource_db).unwrap()).is_ok());
    }

    #[test]
    fn cache_root_journal_probe_is_literal_and_component_bounded() {
        let fixture = Fixture::new();
        let parent = fixture._directory.path();
        let root = parent.join("cache%_literal");
        let child = root.join("nested");
        let sibling = parent.join("cache%_literal-sibling");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&child).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        publish(
            &fixture.resource_db,
            &child,
            ROOT_IDENTITY,
            REPOSITORY_A,
            b"nested debt",
        )
        .unwrap();
        publish(
            &fixture.resource_db,
            &sibling,
            ROOT_IDENTITY,
            REPOSITORY_B,
            b"sibling debt",
        )
        .unwrap();

        assert!(has_rows_at_or_below_root(&fixture.resource_db, &root).unwrap());
        assert!(has_rows_at_or_below_root(&fixture.resource_db, &child).unwrap());
        assert!(!has_rows_at_or_below_root(&fixture.resource_db, &sibling.join("child")).unwrap());
        let no_match = parent.join("cache%_literal-sibling-extra");
        std::fs::create_dir(&no_match).unwrap();
        assert!(!has_rows_at_or_below_root(&fixture.resource_db, &no_match).unwrap());
    }

    #[test]
    fn cache_root_journal_probe_finds_orphan_debt_rows() {
        let fixture = Fixture::new();
        fixture.publish(REPOSITORY_A, b"seed schema");
        let orphan_root = fixture._directory.path().join("orphan-cache");
        std::fs::create_dir(&orphan_root).unwrap();
        let path = path_for_resource_db(&fixture.resource_db).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
            .execute(
                "INSERT INTO rotation_debt(root_path, repository, payload, protocol_version, fresh_store_identity) \
                 VALUES (?1, ?2, ?3, 3, NULL)",
                params![
                    orphan_root.as_os_str().as_bytes(),
                    REPOSITORY_B,
                    b"orphan debt".as_slice()
                ],
            )
            .unwrap();
        let root_rows: i64 = connection
            .query_row(
                "SELECT count(*) FROM rotation_root WHERE root_path=?1",
                params![orphan_root.as_os_str().as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(root_rows, 0);
        drop(connection);

        assert!(has_rows_at_or_below_root(&fixture.resource_db, &orphan_root).unwrap());
        assert!(
            !has_rows_at_or_below_root(
                &fixture.resource_db,
                &fixture._directory.path().join("other-cache")
            )
            .unwrap()
        );
    }
}

#[cfg(test)]
mod root_volume_tests {
    use super::*;

    const SAVED: &[u8] = b"saved-root-identity";
    const LIVE: &[u8] = b"live-root-identity";
    const REPOSITORY: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const VOLUME: [u8; 16] = [0x42; 16];

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let cache_root = base.join("preparation-cache");
        std::fs::create_dir(&cache_root).unwrap();
        (directory, base.join("host-resources.db"), cache_root)
    }

    fn generations(resource_db: &Path, cache_root: &Path) -> (i64, i64, i64) {
        let connection = Connection::open(path_for_resource_db(resource_db).unwrap()).unwrap();
        connection
            .query_row(
                "SELECT generation, completed_generation, lap_generation FROM rotation_root \
                 WHERE root_path=?1",
                params![cache_root.as_os_str().as_bytes()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }

    #[test]
    fn rebinding_keeps_lap_state_and_refuses_a_moved_row_or_pending_debt() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, SAVED, REPOSITORY, b"payload").unwrap();
        record_fresh_store_identity(
            &resource_db,
            &cache_root,
            SAVED,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();

        // Pending debt names the old identity: never rebind under it.
        assert!(
            !bind_root_volume(
                &resource_db,
                &cache_root,
                SAVED,
                LIVE,
                VOLUME,
                "volume_uuid",
                1
            )
            .unwrap()
        );
        complete_verified(
            &resource_db,
            &cache_root,
            SAVED,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        let before = generations(&resource_db, &cache_root);

        // A caller that saw another saved identity changes nothing.
        assert!(
            !bind_root_volume(&resource_db, &cache_root, LIVE, LIVE, VOLUME, "observed", 1)
                .unwrap()
        );
        assert_eq!(
            root_volume_state(&resource_db, &cache_root)
                .unwrap()
                .unwrap()
                .saved_identity,
            SAVED
        );

        assert!(
            bind_root_volume(
                &resource_db,
                &cache_root,
                SAVED,
                LIVE,
                VOLUME,
                "volume_uuid",
                1
            )
            .unwrap()
        );
        let state = root_volume_state(&resource_db, &cache_root)
            .unwrap()
            .unwrap();
        assert_eq!(state.saved_identity, LIVE);
        assert_eq!(state.bound_volume, Some(VOLUME));
        assert!(!state.clean);
        assert_eq!(generations(&resource_db, &cache_root), before);
        assert!(
            load_record(&resource_db, &cache_root, LIVE, REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    /// The binding table is additive: the schema version stays 3 and the
    /// schema check older binaries run still accepts the journal.
    #[test]
    fn the_binding_table_keeps_the_journal_readable_at_schema_three() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, SAVED, REPOSITORY, b"payload").unwrap();
        assert!(
            bind_root_volume(
                &resource_db,
                &cache_root,
                SAVED,
                SAVED,
                VOLUME,
                "observed",
                1
            )
            .unwrap()
        );
        let connection = Connection::open(path_for_resource_db(&resource_db).unwrap()).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(ensure_schema(&connection, false).unwrap());
        validate_schema_before_writer(&connection).unwrap();
    }

    /// A binding recorded for one saved identity does not apply to another.
    #[test]
    fn a_binding_applies_only_to_the_identity_it_was_recorded_with() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, SAVED, REPOSITORY, b"payload").unwrap();
        assert!(
            bind_root_volume(
                &resource_db,
                &cache_root,
                SAVED,
                SAVED,
                VOLUME,
                "observed",
                1
            )
            .unwrap()
        );
        let connection = Connection::open(path_for_resource_db(&resource_db).unwrap()).unwrap();
        connection
            .execute(
                "UPDATE rotation_root SET root_identity=?2 WHERE root_path=?1",
                params![cache_root.as_os_str().as_bytes(), LIVE],
            )
            .unwrap();
        drop(connection);
        assert_eq!(
            root_volume_state(&resource_db, &cache_root)
                .unwrap()
                .unwrap()
                .bound_volume,
            None
        );
    }
}

#[cfg(test)]
mod debt_volume_tests {
    use super::*;

    const ROOT: &[u8] = b"saved-root-identity";
    const REPOSITORY: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    const VOLUME: [u8; 16] = [0x24; 16];

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let cache_root = base.join("preparation-cache");
        std::fs::create_dir(&cache_root).unwrap();
        (directory, base.join("host-resources.db"), cache_root)
    }

    fn bind(resource_db: &Path, cache_root: &Path, payload: &[u8]) -> bool {
        bind_debt_volume(
            resource_db,
            cache_root,
            REPOSITORY,
            payload,
            ROOT,
            VOLUME,
            ROOT_VOLUME_OBSERVED,
        )
        .unwrap()
    }

    /// A binding is written only for the exact journaled payload, and it
    /// names only that payload afterwards.
    #[test]
    fn a_debt_binding_requires_and_names_the_exact_journaled_payload() {
        let (_directory, resource_db, cache_root) = fixture();
        assert!(
            !bind(&resource_db, &cache_root, b"payload"),
            "no journal yet"
        );
        assert!(
            debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_none()
        );
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(!bind(&resource_db, &cache_root, b"other payload"));
        assert!(
            debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_none(),
            "the table is created only by a binding that was written"
        );
        assert!(bind(&resource_db, &cache_root, b"payload"));
        let binding = debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
            .unwrap()
            .unwrap();
        assert_eq!(binding.volume_uuid, VOLUME);
        assert_eq!(binding.root_identity, ROOT);
        assert!(binding.names_payload(b"payload"));
        assert!(!binding.names_payload(b"a later debt"));
    }

    /// The binding outlives its completed debt row: stage proofs of that debt
    /// can remain in the cache after the row is gone.
    #[test]
    fn a_debt_binding_outlives_its_completed_row() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        record_fresh_store_identity(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        assert!(bind(&resource_db, &cache_root, b"payload"));
        complete_verified(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        assert!(
            debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_some()
        );
    }

    /// Additive: the schema version stays 3 and the checks older binaries run
    /// still accept the journal.
    #[test]
    fn the_debt_binding_table_keeps_the_journal_readable_at_schema_three() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(bind(&resource_db, &cache_root, b"payload"));
        let connection = Connection::open(path_for_resource_db(&resource_db).unwrap()).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(ensure_schema(&connection, false).unwrap());
        validate_schema_before_writer(&connection).unwrap();
        drop(connection);
        assert!(
            load_record(&resource_db, &cache_root, ROOT, REPOSITORY)
                .unwrap()
                .is_some()
        );
    }

    /// A completed recovery retires the binding of exactly its payload.
    #[test]
    fn forgetting_a_debt_binding_keeps_a_later_debts_binding() {
        let (_directory, resource_db, cache_root) = fixture();
        forget_debt_volume(&resource_db, &cache_root, REPOSITORY, b"payload").unwrap();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(bind(&resource_db, &cache_root, b"payload"));
        forget_debt_volume(&resource_db, &cache_root, REPOSITORY, b"a later debt").unwrap();
        assert!(
            debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_some()
        );
        forget_debt_volume(&resource_db, &cache_root, REPOSITORY, b"payload").unwrap();
        assert!(
            debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    /// A full binding table no longer blocks new bindings forever: the oldest
    /// binding no journaled debt row holds (leaked) makes room, and a binding
    /// of a pending debt is never evicted.
    #[test]
    fn a_full_binding_table_evicts_the_oldest_leaked_binding() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        // A pending debt of another repository, bound first (the oldest row).
        let pending = format!("{:064x}", u64::MAX);
        publish(&resource_db, &cache_root, ROOT, &pending, b"pending").unwrap();
        assert!(
            bind_debt_volume(
                &resource_db,
                &cache_root,
                &pending,
                b"pending",
                ROOT,
                VOLUME,
                ROOT_VOLUME_OBSERVED,
            )
            .unwrap()
        );
        let path = path_for_resource_db(&resource_db).unwrap();
        let backdate = |repository: &str, at: i64| {
            Connection::open(&path)
                .unwrap()
                .execute(
                    "UPDATE rotation_debt_volume SET recorded_at_ms=?2 WHERE repository=?1",
                    params![repository, at],
                )
                .unwrap();
        };
        backdate(&pending, 1);
        for index in 0..(MAX_DEBT_VOLUME_ROWS - 1) {
            let leaked = format!("{index:064x}");
            assert!(
                insert_debt_volume_for_test(
                    &resource_db,
                    &cache_root,
                    &leaked,
                    b"leaked",
                    ROOT,
                    VOLUME
                )
                .unwrap()
            );
            backdate(&leaked, 10 + index);
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let bound = bind(&resource_db, &cache_root, b"payload");
        drop(installed);
        assert!(bound, "a leaked binding must make room");
        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("preparation_rotation_debt_volume_binding_evicted"),
            Some(&1),
            "{counts:?}"
        );
        assert!(!counts.contains_key("preparation_rotation_debt_volume_binding_cap_reached"));
        assert!(
            debt_volume_binding(&resource_db, &cache_root, &pending)
                .unwrap()
                .is_some(),
            "the oldest row is a pending debt's binding and stays"
        );
        assert!(
            debt_volume_binding(&resource_db, &cache_root, &format!("{:064x}", 0))
                .unwrap()
                .is_none(),
            "the oldest leaked binding is the one evicted"
        );
        assert!(
            debt_volume_binding(&resource_db, &cache_root, &format!("{:064x}", 1))
                .unwrap()
                .is_some()
        );
    }

    /// Keys are read back only under the UUID they were recorded with, and
    /// each root keeps a bounded number of them per UUID.
    #[test]
    fn volume_keys_are_read_per_uuid_and_bounded() {
        let (_directory, resource_db, cache_root) = fixture();
        // A root row with no pending debt: nothing protects old keys.
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        record_fresh_store_identity(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        complete_verified(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        assert!(
            volume_keys(&resource_db, &cache_root, VOLUME)
                .unwrap()
                .is_empty()
        );
        assert!(record_volume_key(&resource_db, &cache_root, "41:1900", VOLUME).unwrap());
        assert!(record_volume_key(&resource_db, &cache_root, "48:2400", [0x25; 16]).unwrap());
        assert_eq!(
            volume_keys(&resource_db, &cache_root, VOLUME).unwrap(),
            vec!["41:1900".to_owned()]
        );
        for device in 0..(2 * MAX_VOLUME_KEYS_PER_ROOT) {
            record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME).unwrap();
        }
        assert_eq!(
            volume_keys(&resource_db, &cache_root, VOLUME)
                .unwrap()
                .len(),
            MAX_VOLUME_KEYS_PER_ROOT as usize
        );
        assert_eq!(
            volume_keys(&resource_db, &cache_root, [0x25; 16]).unwrap(),
            vec!["48:2400".to_owned()],
            "pruning one UUID's keys never removes another UUID's"
        );
        assert!(record_volume_key(&resource_db, &cache_root, "x", VOLUME).is_err());
    }

    /// While the root has a pending debt, or a debt binding names the UUID,
    /// no key of that UUID is pruned, up to a hard bound that refuses.
    #[test]
    fn volume_keys_a_pending_debt_may_need_are_never_pruned() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        let first = "1:aa";
        assert!(record_volume_key(&resource_db, &cache_root, first, VOLUME).unwrap());
        for device in 2..(2 * MAX_VOLUME_KEYS_PER_ROOT) {
            assert!(
                record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME)
                    .unwrap()
            );
        }
        let keys = volume_keys(&resource_db, &cache_root, VOLUME).unwrap();
        assert!(keys.iter().any(|key| key == first), "{keys:?}");
        assert_eq!(keys.len(), (2 * MAX_VOLUME_KEYS_PER_ROOT - 1) as usize);

        // The debt row completes but its binding stays (a stage proof can
        // outlive the row): its UUID's keys are still kept.
        assert!(bind(&resource_db, &cache_root, b"payload"));
        record_fresh_store_identity(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        complete_verified(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        assert!(record_volume_key(&resource_db, &cache_root, "900:aa", VOLUME).unwrap());
        assert!(
            volume_keys(&resource_db, &cache_root, VOLUME)
                .unwrap()
                .iter()
                .any(|key| key == first)
        );

        // Protected keys stop at the hard bound: the next one is refused.
        for device in 1000..(1000 + MAX_PROTECTED_VOLUME_KEYS) {
            let _ = record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME)
                .unwrap();
        }
        assert!(
            !record_volume_key(&resource_db, &cache_root, "99999:aa", VOLUME).unwrap(),
            "past the bound a key is refused, never recorded by pruning another"
        );
        assert!(
            volume_keys(&resource_db, &cache_root, VOLUME)
                .unwrap()
                .iter()
                .any(|key| key == first)
        );
    }

    /// Re-recording the same key and UUID writes nothing; a new UUID for the
    /// key is a change and is written.
    #[test]
    fn recording_an_unchanged_volume_key_writes_nothing() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(record_volume_key(&resource_db, &cache_root, "41:1900", VOLUME).unwrap());
        let path = path_for_resource_db(&resource_db).unwrap();
        let recorded_at = || -> (i64, Vec<u8>) {
            Connection::open(&path)
                .unwrap()
                .query_row(
                    "SELECT recorded_at_ms, volume_uuid FROM rotation_volume_key \
                     WHERE filesystem_key='41:1900'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        };
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE rotation_volume_key SET recorded_at_ms=7", [])
            .unwrap();
        assert!(record_volume_key(&resource_db, &cache_root, "41:1900", VOLUME).unwrap());
        assert_eq!(
            recorded_at(),
            (7, VOLUME.to_vec()),
            "no write for no change"
        );
        assert!(record_volume_key(&resource_db, &cache_root, "41:1900", [0x25; 16]).unwrap());
        let (at, uuid) = recorded_at();
        assert_ne!(at, 7);
        assert_eq!(uuid, [0x25; 16].to_vec());
    }

    /// Complete `REPOSITORY`'s debt with `payload` the way recovery does:
    /// the journal row first, then its binding.
    fn complete_and_forget(resource_db: &Path, cache_root: &Path, payload: &[u8]) {
        record_fresh_store_identity(resource_db, cache_root, ROOT, REPOSITORY, payload, b"fresh")
            .unwrap();
        complete_verified(resource_db, cache_root, ROOT, REPOSITORY, payload, b"fresh").unwrap();
        forget_debt_volume(resource_db, cache_root, REPOSITORY, payload).unwrap();
    }

    /// Recovery records keys only while a debt protects them, so the trim
    /// must happen when the protection lifts: the debt row completing trims
    /// the UUIDs no binding names, and forgetting the binding trims the rest.
    #[test]
    fn keys_recorded_under_protection_are_trimmed_once_the_debt_completes() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(bind(&resource_db, &cache_root, b"payload"));
        let other = [0x25; 16];
        for device in 0..(2 * MAX_VOLUME_KEYS_PER_ROOT) {
            assert!(
                record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME)
                    .unwrap()
            );
            assert!(
                record_volume_key(&resource_db, &cache_root, &format!("{device}:bb"), other)
                    .unwrap()
            );
        }
        let count = |uuid| volume_keys(&resource_db, &cache_root, uuid).unwrap().len();
        let all = (2 * MAX_VOLUME_KEYS_PER_ROOT) as usize;
        assert_eq!((count(VOLUME), count(other)), (all, all), "protected");

        record_fresh_store_identity(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        complete_verified(
            &resource_db,
            &cache_root,
            ROOT,
            REPOSITORY,
            b"payload",
            b"fresh",
        )
        .unwrap();
        assert_eq!(
            (count(VOLUME), count(other)),
            (all, MAX_VOLUME_KEYS_PER_ROOT as usize),
            "the binding still protects its own volume's keys"
        );
        forget_debt_volume(&resource_db, &cache_root, REPOSITORY, b"payload").unwrap();
        assert_eq!(count(VOLUME), MAX_VOLUME_KEYS_PER_ROOT as usize);
    }

    /// A root and volume at the protected-key cap refuse new keys only while
    /// the debt is pending; once it completes they record keys again.
    #[test]
    fn a_root_at_the_key_cap_records_keys_again_once_its_debt_completes() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(bind(&resource_db, &cache_root, b"payload"));
        for device in 0..MAX_PROTECTED_VOLUME_KEYS {
            assert!(
                record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME)
                    .unwrap()
            );
        }
        assert!(
            !record_volume_key(&resource_db, &cache_root, "99999:aa", VOLUME).unwrap(),
            "refused while the debt still needs every key"
        );
        complete_and_forget(&resource_db, &cache_root, b"payload");
        assert!(record_volume_key(&resource_db, &cache_root, "99999:aa", VOLUME).unwrap());
        let keys = volume_keys(&resource_db, &cache_root, VOLUME).unwrap();
        assert_eq!(keys.len(), MAX_VOLUME_KEYS_PER_ROOT as usize);
        assert!(keys.contains(&"99999:aa".to_owned()));
        // A later debt on the same root protects again from its first key.
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"later").unwrap();
        for device in 100_000..100_020 {
            assert!(
                record_volume_key(&resource_db, &cache_root, &format!("{device}:aa"), VOLUME)
                    .unwrap()
            );
        }
        assert_eq!(
            volume_keys(&resource_db, &cache_root, VOLUME)
                .unwrap()
                .len(),
            MAX_VOLUME_KEYS_PER_ROOT as usize + 20
        );
    }

    /// An eviction is counted only once its transaction commits: a binding
    /// refused at the cap rolls its evictions back and counts none.
    #[test]
    fn binding_evictions_are_counted_only_when_committed() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        for index in 0..MAX_DEBT_VOLUME_ROWS {
            assert!(
                insert_debt_volume_for_test(
                    &resource_db,
                    &cache_root,
                    &format!("{index:064x}"),
                    b"leaked",
                    ROOT,
                    VOLUME
                )
                .unwrap()
            );
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        // Not journaled: refused before any eviction can commit.
        assert!(!bind(&resource_db, &cache_root, b"other payload"));
        let refused = recorder.totals().1;
        assert!(bind(&resource_db, &cache_root, b"payload"));
        drop(installed);
        assert!(
            !refused.contains_key("preparation_rotation_debt_volume_binding_evicted"),
            "{refused:?}"
        );
        assert_eq!(
            recorder
                .totals()
                .1
                .get("preparation_rotation_debt_volume_binding_evicted"),
            Some(&1)
        );
    }

    #[test]
    fn a_nil_volume_uuid_is_never_bound() {
        let (_directory, resource_db, cache_root) = fixture();
        publish(&resource_db, &cache_root, ROOT, REPOSITORY, b"payload").unwrap();
        assert!(
            bind_debt_volume(
                &resource_db,
                &cache_root,
                REPOSITORY,
                b"payload",
                ROOT,
                [0; 16],
                ROOT_VOLUME_OBSERVED,
            )
            .is_err()
        );
    }
}

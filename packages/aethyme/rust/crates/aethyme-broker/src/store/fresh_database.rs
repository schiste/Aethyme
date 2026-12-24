//! Atomic publication of a new repository-local broker database.
//!
//! Existing databases stay on the ordinary migration path. A new database is
//! built at a private sibling name with its compatibility floor and
//! `fresh_unbound` identity already committed, then published with a
//! no-replace hard link. This module does not create a worktree root or run
//! startup reconciliation; the broker lifecycle gates root-dependent writes
//! until an explicit worktree-start reservation is durably completed.
//!
//! Safe fresh-database publication and identity-bound root writes are currently
//! supported on Unix platforms, including the macOS/Linux target family. A
//! non-Unix build refuses an absent database and refuses identity-bound v54
//! rows; compatible legacy-unbound databases retain their existing migration
//! path. Equivalent safe filesystem identity and no-replace publication
//! primitives are required before enabling fresh bindings elsewhere.

#[cfg(not(unix))]
use super::repository_binding::RepositoryWorktreeBindingState;
use super::*;

mod binding_locks;
mod entry_points;
mod legacy_check;

pub(crate) use binding_locks::acquire_repository_binding_lock;
pub(crate) use binding_locks::acquire_repository_binding_lock_for_explicit_recovery;
pub(super) use entry_points::open_existing_for_explicit_recovery;
pub(super) use entry_points::open_in_repo;
pub(super) use legacy_check::verify_legacy_database_file_for_binding;

#[cfg(unix)]
const FRESH_DATABASE_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(unix)]
const FRESH_DATABASE_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(unix)]
const FRESH_DATABASE_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(unix)]
const FRESH_DATABASE_MAX_INTEGRITY_ROWS: usize = 64;

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;

    #[test]
    fn fresh_database_refuses_without_creating_the_database_or_parent() {
        let owner = tempfile::tempdir().unwrap();
        let repo_root = owner.path().join("repository");
        std::fs::create_dir(&repo_root).unwrap();
        let database = repo_root.join(".aethyme/broker.db");

        let error = match open_in_repo(&repo_root, &database) {
            Ok(_) => panic!("non-Unix fresh database publication must refuse"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            BrokerError::InvalidRepositoryWorktreeBinding(message)
                if message.contains("safe fresh repository database publication is currently supported only on Unix")
        ));
        assert!(!database.exists());
        assert!(!repo_root.join(".aethyme").exists());
    }
}

#[cfg(unix)]
mod unix {
    use super::super::repository_binding::{
        RepositoryRootIdentity, RepositoryWorktreeBinding, RepositoryWorktreeBindingOrigin,
        RepositoryWorktreeBindingState,
    };
    use super::*;
    use std::ffi::{CString, OsString};
    use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
    use std::io::Read;
    use std::num::NonZeroU64;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use std::thread;
    use std::time::{Duration, Instant};

    mod binding_identity;
    mod current_open;
    mod directory_sync;
    mod existing_open;
    mod header;
    mod identity;
    mod legacy_files;
    mod locks;
    mod opening;
    mod parent_directory;
    mod path_names;
    mod path_preparation;
    mod private_files;
    mod probe_file;
    mod probe_result;
    mod publication;
    mod refusals;
    mod schema_checks;
    mod sidecar_checks;
    mod sidecar_rules;
    mod size_bounds;
    mod stage_creation;
    mod verification;
    #[cfg(test)]
    use header::Header;

    use binding_identity::validate_binding_identity;
    use current_open::open_verified_current;
    use current_open::same_inode;
    use directory_sync::sync_directory;
    use existing_open::open_existing;
    use existing_open::open_existing_locked;
    use header::read_header;
    use identity::VerifiedRepositoryIdentity;
    use legacy_files::open_legacy_regular;
    pub(super) use legacy_files::verify_legacy_database_file_for_binding;
    use legacy_files::verify_named_legacy_file;
    use locks::acquire_bootstrap_lock;
    pub(super) use locks::acquire_repository_binding_lock;
    pub(super) use locks::acquire_repository_binding_lock_for_explicit_recovery;
    pub(super) use opening::open_existing_for_explicit_recovery;
    pub(super) use opening::open_in_repo;
    use parent_directory::effective_uid;
    use parent_directory::open_verified_parent;
    use parent_directory::verify_parent;
    use path_names::absolute_path;
    use path_names::append_suffix;
    use path_names::sibling_path;
    use path_preparation::prepare_paths;
    use path_preparation::prepare_paths_for_explicit_recovery;
    use private_files::checked_private_file;
    use private_files::file_identity;
    use private_files::open_private_regular;
    use private_files::verify_named_file;
    use probe_file::SqliteProbeFile;
    use publication::publish_verified_stage;
    use publication::recover_published_stage_link;
    use refusals::io_error;
    use refusals::refusal;
    use refusals::sqlite_probe_error;
    use schema_checks::read_compatibility_floor;
    use schema_checks::strict_compatibility_floor;
    use schema_checks::strict_schema_version;
    use schema_checks::verify_integrity;
    use sidecar_checks::check_existing_sidecars;
    use sidecar_checks::check_sidecars;
    use sidecar_checks::lstat_optional;
    use sidecar_rules::SIDECAR_RECHECK_PAUSE;
    use sidecar_rules::SIDECAR_SETTLE_LIMIT;
    use sidecar_rules::SidecarCheckStage;
    use sidecar_rules::SidecarMetadataViolation;
    use sidecar_rules::sidecar_check_refusal;
    use sidecar_rules::sidecar_metadata_violation;
    use sidecar_rules::sidecar_snapshot_violation;
    use size_bounds::ensure_file_size;
    use size_bounds::ensure_page_bound;
    use stage_creation::capture_identity_base;
    use stage_creation::create_and_initialize_stage;
    use stage_creation::fresh_nonce;
    use verification::DatabaseProof;
    use verification::VerifiedDatabase;
    use verification::verify_database;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct DirectoryIdentity {
        device: u64,
        inode: u64,
        uid: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct FileIdentity {
        device: u64,
        inode: u64,
        uid: u32,
        mode: u32,
    }

    const SQLITE_PROBE_ABI_V1: u32 = 1;

    const SQLITE_PROBE_MAIN_DATABASE: u32 = 1;

    const SQLITE_PROBE_SIDECAR: u32 = 2;

    const SQLITE_PROBE_CAPACITY_REFUSAL: i32 = 0x4159_5001;

    #[repr(C)]
    #[derive(Default)]
    struct SqliteProbeResultV1 {
        abi_version: u32,
        struct_size: u32,
        handle: u64,
        device: u64,
        inode: u64,
        size: u64,
        links: u64,
        uid: u64,
        mode: u64,
    }

    unsafe extern "C" {
        fn sqlite3_aethyme_probe_acquire_v1(
            path: *const std::ffi::c_char,
            kind: u32,
            out: *mut SqliteProbeResultV1,
        ) -> std::ffi::c_int;
        fn sqlite3_aethyme_probe_metadata_v1(
            handle: u64,
            out: *mut SqliteProbeResultV1,
        ) -> std::ffi::c_int;
        fn sqlite3_aethyme_probe_release_v1(handle: u64) -> std::ffi::c_int;
    }

    #[derive(Clone, Copy, Debug)]
    struct ProbeMetadata {
        device: u64,
        inode: u64,
        size: u64,
        links: u64,
        uid: u32,
        mode: u32,
    }

    trait GuardMetadata {
        fn is_regular_file(&self) -> bool;
        fn device_number(&self) -> u64;
        fn inode_number(&self) -> u64;
        fn byte_len(&self) -> u64;
        fn link_count(&self) -> u64;
        fn owner_uid(&self) -> u32;
        fn permission_mode(&self) -> u32;
    }

    impl GuardMetadata for Metadata {
        fn is_regular_file(&self) -> bool {
            self.is_file()
        }

        fn device_number(&self) -> u64 {
            MetadataExt::dev(self)
        }

        fn inode_number(&self) -> u64 {
            MetadataExt::ino(self)
        }

        fn byte_len(&self) -> u64 {
            self.len()
        }

        fn link_count(&self) -> u64 {
            MetadataExt::nlink(self)
        }

        fn owner_uid(&self) -> u32 {
            MetadataExt::uid(self)
        }

        fn permission_mode(&self) -> u32 {
            MetadataExt::mode(self)
        }
    }

    impl GuardMetadata for ProbeMetadata {
        fn is_regular_file(&self) -> bool {
            u64::from(self.mode) & u64::from(libc::S_IFMT) == u64::from(libc::S_IFREG)
        }

        fn device_number(&self) -> u64 {
            self.device
        }

        fn inode_number(&self) -> u64 {
            self.inode
        }

        fn byte_len(&self) -> u64 {
            self.size
        }

        fn link_count(&self) -> u64 {
            self.links
        }

        fn owner_uid(&self) -> u32 {
            self.uid
        }

        fn permission_mode(&self) -> u32 {
            self.mode
        }
    }

    struct DbPaths {
        logical_path: PathBuf,
        final_path: PathBuf,
        stage_path: PathBuf,
        lock_path: PathBuf,
        parent_path: PathBuf,
        parent_identity: DirectoryIdentity,
        binding_scope: super::repository_identity::RepositoryBindingScope,
    }

    struct IdentityBase {
        repository_root: PathBuf,
        git_common_dir: PathBuf,
        repository_key: String,
        broker_db_path: PathBuf,
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::store::repository_binding::{
            LegacyRepositoryRootConfirmation, RepositoryWorktreeRootLayout,
        };
        use crate::store::repository_identity::RepositoryBindingScope;
        use std::os::unix::fs::PermissionsExt;

        fn init_repository(repo_root: &Path) {
            let output = std::process::Command::new("git")
                .args(["init", "-q", "-b", "main"])
                .current_dir(repo_root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .expect("git is installed for repository-backed broker tests");
            assert!(
                output.status.success(),
                "git init failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        #[test]
        fn fresh_database_sidecars_match_runtime_ignore_prefix() {
            let repo = tempfile::tempdir().unwrap();
            // The prepared paths are canonical; macOS's temp directory is not.
            let root = repo.path().canonicalize().unwrap();
            init_repository(&root);
            let database = root.join(".aethyme/broker.db");
            let paths = prepare_paths(&root, &database).unwrap();

            for path in [&paths.stage_path, &paths.lock_path] {
                let relative = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_str()
                    .expect("database sidecar path is valid UTF-8");
                assert!(
                    crate::runtime_paths::is_broker_runtime_path(relative),
                    "database sidecar must match the existing broker runtime ignore prefix: {relative}"
                );
            }
        }

        #[test]
        fn metadata_probe_preserves_sqlite_locks_and_reclaims_capacity() {
            const CHILD_DB_ENV: &str = "AETHYME_TEST_SQLITE_PROBE_LOCK_DB";
            const CHILD_EXPECT_ENV: &str = "AETHYME_TEST_SQLITE_PROBE_LOCK_EXPECT";
            const CAPACITY_CHILD_ENV: &str = "AETHYME_TEST_SQLITE_PROBE_CAPACITY_CHILD";
            const TEST_NAME: &str = concat!(
                "store::fresh_database::unix::tests::",
                "metadata_probe_preserves_sqlite_locks_and_reclaims_capacity",
            );

            if let Some(database) = std::env::var_os(CHILD_DB_ENV) {
                run_lock_child_case(&database, CHILD_EXPECT_ENV);
                return;
            }

            if std::env::var_os(CAPACITY_CHILD_ENV).is_some() {
                run_probe_capacity_child(
                    TEST_NAME,
                    CHILD_DB_ENV,
                    CHILD_EXPECT_ENV,
                    CAPACITY_CHILD_ENV,
                );
                println!("AETHYME_SQLITE_PROBE_CAPACITY_CHILD_OK");
                return;
            }

            let temp = tempfile::tempdir().expect("isolated test directory");
            // These databases open without following symlinks, and macOS's temp
            // directory passes through one.
            let root = temp
                .path()
                .canonicalize()
                .expect("resolve the test directory");
            let raw_control_db = root.join("raw-close-control.db");
            let guarded_db = root.join("guarded-probe.db");
            create_delete_journal_database(&raw_control_db);
            create_delete_journal_database(&guarded_db);

            // Independent control: closing any descriptor for this inode in
            // the parent's process releases its POSIX locks. Keep this
            // disposable database free of data writes.
            let raw_control = open_immediate_parent(&raw_control_db);
            let raw = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
                .open(&raw_control_db)
                .expect("raw-close control opens the existing regular file");
            drop(raw);
            run_lock_child(
                &raw_control_db,
                "available",
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );
            raw_control
                .execute_batch("ROLLBACK")
                .expect("control parent rolls back without data changes");
            drop(raw_control);

            let guarded_parent = open_immediate_parent(&guarded_db);
            drop(
                open_private_regular(&guarded_db, 1, "private-open lock regression")
                    .expect("the owned mode-0600 database passes private-file checks"),
            );
            run_lock_child(
                &guarded_db,
                "busy",
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );
            guarded_parent
                .execute_batch("ROLLBACK")
                .expect("guarded parent releases its rollback-journal lock");
            run_lock_child(
                &guarded_db,
                "available",
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );
            drop(guarded_parent);

            let wal_repo = temp.path().join("wal-repository");
            std::fs::create_dir(&wal_repo).expect("create isolated WAL repository root");
            let (paths, base, verified) = create_verified_stage(&wal_repo);
            let published = publish_verified_stage(&paths, &base, &verified)
                .expect("publish a real bound fresh database for WAL checks");
            drop(published);

            let wal_parent = Connection::open_with_flags(
                &paths.final_path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .expect("open the published database for WAL lock assertions");
            let journal_mode: String = wal_parent
                .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                .expect("select WAL mode for the sidecar case");
            assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
            wal_parent
                .execute_batch("BEGIN IMMEDIATE")
                .expect("parent holds SQLite's WAL writer lock");

            let wal_path = append_suffix(&paths.final_path, "-wal");
            let shm_path = append_suffix(&paths.final_path, "-shm");
            assert!(
                wal_path.is_file(),
                "active WAL writer creates its WAL sidecar"
            );
            assert!(
                shm_path.is_file(),
                "active WAL writer creates its SHM sidecar"
            );

            let reverified = verify_database(
                &paths,
                &paths.final_path,
                &base,
                DatabaseProof::PublishedUnbound { expected_links: 1 },
            )
            .expect("full published-database verification succeeds during a WAL writer");
            assert_eq!(reverified.identity, verified.identity);
            run_lock_child(
                &paths.final_path,
                "busy",
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );

            wal_parent
                .execute_batch("ROLLBACK")
                .expect("WAL parent releases its writer transaction");
            run_lock_child(
                &paths.final_path,
                "available",
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );
            drop(wal_parent);

            run_capacity_child_process(
                TEST_NAME,
                CHILD_DB_ENV,
                CHILD_EXPECT_ENV,
                CAPACITY_CHILD_ENV,
            );
        }

        fn run_lock_child_case(database: &std::ffi::OsStr, expected_env: &str) {
            let expected = std::env::var(expected_env).expect("child expectation is set");
            let connection = Connection::open_with_flags(
                PathBuf::from(database),
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .expect("child opens the existing test database");
            connection
                .busy_timeout(Duration::ZERO)
                .expect("zero busy timeout is accepted");

            match connection.execute_batch("BEGIN IMMEDIATE") {
                Ok(()) => {
                    connection
                        .execute_batch("ROLLBACK")
                        .expect("child releases its immediate transaction");
                    assert_eq!(expected, "available", "the database must be locked");
                }
                Err(rusqlite::Error::SqliteFailure(failure, _)) => {
                    assert_eq!(failure.code, rusqlite::ErrorCode::DatabaseBusy);
                    assert_eq!(failure.extended_code, rusqlite::ffi::SQLITE_BUSY);
                    assert_eq!(expected, "busy", "the database lock unexpectedly vanished");
                }
                Err(error) => panic!("expected exact SQLITE_BUSY or success, got {error:?}"),
            }
            println!("AETHYME_SQLITE_PROBE_LOCK_CHILD_OK:{expected}");
        }

        fn run_lock_child(
            database: &Path,
            expected: &str,
            test_name: &str,
            database_env: &str,
            expected_env: &str,
            capacity_child_env: &str,
        ) {
            let mut command = std::process::Command::new(
                std::env::current_exe().expect("locate this unit-test binary"),
            );
            command
                .args(["--exact", test_name, "--nocapture"])
                .env(database_env, database)
                .env(expected_env, expected)
                .env_remove(capacity_child_env);
            let output = match crate::bounded_output::output_limited(
                &mut command,
                Duration::from_secs(15),
                64 * 1024,
            )
            .expect("launch the exact child lock probe")
            {
                crate::bounded_output::LimitedOutput::Completed(output) => output,
                crate::bounded_output::LimitedOutput::Deadline => {
                    panic!("child lock probe exceeded its 15-second budget")
                }
                crate::bounded_output::LimitedOutput::OutputLimit => {
                    panic!("child lock probe exceeded its 64 KiB output cap")
                }
            };
            assert!(
                output.status.success(),
                "child expected {expected:?}: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let marker = format!("AETHYME_SQLITE_PROBE_LOCK_CHILD_OK:{expected}");
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == marker.as_str()),
                "exact child test did not emit its validated result marker: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn run_capacity_child_process(
            test_name: &str,
            database_env: &str,
            expected_env: &str,
            capacity_child_env: &str,
        ) {
            let mut command = std::process::Command::new(
                std::env::current_exe().expect("locate this unit-test binary"),
            );
            command
                .args(["--exact", test_name, "--nocapture"])
                .env(capacity_child_env, "1")
                .env_remove(database_env)
                .env_remove(expected_env);
            let output = match crate::bounded_output::output_limited(
                &mut command,
                Duration::from_secs(30),
                64 * 1024,
            )
            .expect("launch the exact isolated probe-capacity case")
            {
                crate::bounded_output::LimitedOutput::Completed(output) => output,
                crate::bounded_output::LimitedOutput::Deadline => {
                    panic!("probe-capacity child exceeded its 30-second budget")
                }
                crate::bounded_output::LimitedOutput::OutputLimit => {
                    panic!("probe-capacity child exceeded its 64 KiB output cap")
                }
            };
            assert!(
                output.status.success(),
                "capacity child failed: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == "AETHYME_SQLITE_PROBE_CAPACITY_CHILD_OK"),
                concat!(
                    "exact capacity child did not emit its validated result marker: ",
                    "stdout={} stderr={}",
                ),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn run_probe_capacity_child(
            test_name: &str,
            database_env: &str,
            expected_env: &str,
            capacity_child_env: &str,
        ) {
            let temp = tempfile::tempdir().expect("isolated capacity test directory");
            let wal_repo = temp.path().join("wal-repository");
            std::fs::create_dir(&wal_repo).expect("create isolated WAL repository root");
            let (paths, base, verified) = create_verified_stage(&wal_repo);
            let published = publish_verified_stage(&paths, &base, &verified)
                .expect("publish a real bound fresh database for capacity checks");
            drop(published);

            let wal_parent = Connection::open_with_flags(
                &paths.final_path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .expect("open the published database for capacity checks");
            let journal_mode: String = wal_parent
                .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                .expect("select WAL mode for capacity checks");
            assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
            wal_parent
                .execute_batch("BEGIN IMMEDIATE")
                .expect("capacity parent holds the WAL writer lock");

            let shm_path = append_suffix(&paths.final_path, "-shm");
            assert!(
                shm_path.is_file(),
                "active WAL writer creates its SHM sidecar"
            );
            let alias = temp.path().join("shm-hard-link-alias");
            std::fs::hard_link(&shm_path, &alias)
                .expect("create a disposable hard-link alias to the live SHM inode");
            let (alias_probe, alias_metadata) =
                SqliteProbeFile::open(&alias, SQLITE_PROBE_SIDECAR, "live SHM alias regression")
                    .expect("native metadata probe opens the live SHM alias");
            assert_eq!(alias_metadata.link_count(), 2);
            drop(alias_probe);
            let alias_refusal = check_existing_sidecars(&paths, &paths.final_path)
                .expect_err("the production guard rejects a second SHM hard link");
            assert!(
                alias_refusal.to_string().contains("with one link"),
                "unexpected refusal for the SHM hard-link alias: {alias_refusal}",
            );
            std::fs::remove_file(&alias).expect("remove the disposable SHM alias");
            check_existing_sidecars(&paths, &paths.final_path)
                .expect("the actual sidecars return to their expected single-link state");

            verify_database(
                &paths,
                &paths.final_path,
                &base,
                DatabaseProof::PublishedUnbound { expected_links: 1 },
            )
            .expect("full verification succeeds while capacity case holds a WAL writer");

            let mut successful_checks = 0usize;
            let mut saw_capacity_refusal = false;
            for _ in 0..=128 {
                match check_existing_sidecars(&paths, &paths.final_path) {
                    Ok(()) => successful_checks += 1,
                    Err(error)
                        if error
                            .to_string()
                            .contains("probe capacity (128 descriptors)") =>
                    {
                        saw_capacity_refusal = true;
                        break;
                    }
                    Err(error) => panic!("sidecar check failed before capacity: {error}"),
                }
            }
            assert!(
                saw_capacity_refusal,
                "persistent WAL references must cause an explicit bounded-capacity refusal"
            );
            assert!(
                successful_checks >= 120,
                "expected one retained SHM probe per pass, got {} successful passes",
                successful_checks,
            );

            run_lock_child(
                &paths.final_path,
                "busy",
                test_name,
                database_env,
                expected_env,
                capacity_child_env,
            );
            wal_parent
                .execute_batch("ROLLBACK")
                .expect("capacity parent releases the WAL writer lock");
            run_lock_child(
                &paths.final_path,
                "available",
                test_name,
                database_env,
                expected_env,
                capacity_child_env,
            );
            drop(wal_parent);

            // A stale token must not release a newer token that reused its
            // table cell. Both live records remain readable after rejection.
            let (first, _) = SqliteProbeFile::open(
                &paths.final_path,
                SQLITE_PROBE_MAIN_DATABASE,
                "stale-token first probe",
            )
            .expect("first probe acquires a token");
            let stale_handle = first.handle.get();
            let (second, _) = SqliteProbeFile::open(
                &paths.final_path,
                SQLITE_PROBE_MAIN_DATABASE,
                "stale-token second probe",
            )
            .expect("second probe acquires an independent token");
            drop(first);
            let (third, _) = SqliteProbeFile::open(
                &paths.final_path,
                SQLITE_PROBE_MAIN_DATABASE,
                "stale-token replacement probe",
            )
            .expect("replacement probe can reuse a released slot");
            assert_eq!(
                third.handle.get() & 0xff,
                stale_handle & 0xff,
                "replacement token reuses the released token-table cell",
            );
            assert_ne!(third.handle.get(), stale_handle);
            // SAFETY: this deliberately replays an invalidated opaque token to
            // verify the helper rejects it without touching a live token.
            let stale_release = unsafe { sqlite3_aethyme_probe_release_v1(stale_handle) };
            assert_eq!(stale_release, rusqlite::ffi::SQLITE_MISUSE);
            second
                .metadata_snapshot(&paths.final_path, "stale-token second probe")
                .expect("stale-token rejection leaves the second token valid");
            third
                .metadata_snapshot(&paths.final_path, "stale-token replacement probe")
                .expect("stale-token rejection leaves the replacement token valid");
            drop((second, third));

            let mut held = Vec::with_capacity(128);
            for _ in 0..128 {
                let (probe, _) = SqliteProbeFile::open(
                    &paths.final_path,
                    SQLITE_PROBE_MAIN_DATABASE,
                    "descriptor-capacity recovery",
                )
                .expect("all slots are reclaimed after the WAL connection closes");
                held.push(probe);
            }
            let overflow = match SqliteProbeFile::open(
                &paths.final_path,
                SQLITE_PROBE_MAIN_DATABASE,
                "descriptor-capacity boundary",
            ) {
                Ok((probe, _)) => {
                    drop(probe);
                    panic!("the 129th live probe must refuse at fixed capacity");
                }
                Err(error) => error,
            };
            assert!(
                overflow
                    .to_string()
                    .contains("probe capacity (128 descriptors)")
            );
            drop(held);
            let (recovered, _) = SqliteProbeFile::open(
                &paths.final_path,
                SQLITE_PROBE_MAIN_DATABASE,
                "descriptor-capacity post-release recovery",
            )
            .expect("releasing a full batch returns probe capacity");
            drop(recovered);
        }

        fn create_delete_journal_database(path: &Path) {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

            let created = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .expect("create a fresh mode-0600 database inode");
            drop(created);

            let connection = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .expect("initialize the existing database file");
            let journal_mode: String = connection
                .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
                .expect("select rollback-journal mode");
            assert_eq!(journal_mode.to_ascii_lowercase(), "delete");
            connection
                .execute_batch("CREATE TABLE lock_probe (value INTEGER NOT NULL);")
                .expect("create fixture schema before lock assertions");
            drop(connection);
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .expect("keep the database private after SQLite initialization");
            let metadata = std::fs::metadata(path).expect("inspect the initialized database");
            assert_eq!(metadata.uid(), effective_uid());
            assert_eq!(metadata.mode() & 0o777, 0o600);
            assert_eq!(metadata.nlink(), 1);
        }

        fn open_immediate_parent(path: &Path) -> Connection {
            let connection = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .expect("parent opens the existing database");
            let journal_mode: String = connection
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .expect("read the existing journal mode");
            assert_eq!(journal_mode.to_ascii_lowercase(), "delete");
            connection
                .execute_batch("BEGIN IMMEDIATE")
                .expect("parent holds SQLite's rollback-journal RESERVED lock");
            connection
        }

        fn create_verified_stage(repo_root: &Path) -> (DbPaths, IdentityBase, VerifiedDatabase) {
            init_repository(repo_root);
            let requested_db_path = repo_root.join(".aethyme/broker.db");
            let paths = prepare_paths(repo_root, &requested_db_path).unwrap();
            let base = capture_identity_base(repo_root, &paths.final_path).unwrap();
            let identity = RepositoryRootIdentity {
                repository_root: base.repository_root.clone(),
                git_common_dir: base.git_common_dir.clone(),
                repository_key: base.repository_key.clone(),
                broker_db_path: base.broker_db_path.clone(),
                bootstrap_nonce: fresh_nonce(&paths.final_path).unwrap(),
            };
            create_and_initialize_stage(&paths, &identity).unwrap();
            let verified = verify_database(
                &paths,
                &paths.stage_path,
                &base,
                DatabaseProof::UnpublishedStage,
            )
            .unwrap();
            assert!(verified.identity.matches_fresh(&identity));
            (paths, base, verified)
        }

        #[test]
        fn fresh_stage_rejects_tampered_compatibility_floor() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, base, _verified) = create_verified_stage(repo.path());
            let expected_floor = crate::schema::MIN_COMPATIBLE_SCHEMA.max(54);
            for floor in [expected_floor - 1, expected_floor + 1] {
                let connection = Connection::open(&paths.stage_path).unwrap();
                connection
                    .execute(
                        "UPDATE meta SET value = ?1 WHERE key = 'min_compatible_schema'",
                        [floor.to_string()],
                    )
                    .unwrap();
                drop(connection);
                let error = match verify_database(
                    &paths,
                    &paths.stage_path,
                    &base,
                    DatabaseProof::UnpublishedStage,
                ) {
                    Ok(_) => panic!("a changed floor must refuse fresh publication"),
                    Err(error) => error,
                };
                assert!(error.to_string().contains(&format!(
                    "fresh database compatibility floor is {floor}, expected {expected_floor}"
                )));
            }
        }

        fn prepare_legacy_database(
            repo_root: &Path,
        ) -> (DbPaths, BrokerStore, LegacyRepositoryRootConfirmation) {
            init_repository(repo_root);
            let requested_db_path = repo_root.join(".aethyme/broker.db");
            fs::create_dir_all(requested_db_path.parent().unwrap()).unwrap();
            let paths = prepare_paths(repo_root, &requested_db_path).unwrap();
            // Seed a legacy database, then attach its invoking repository scope
            // before constructing a confirmation for the scoped binding API.
            drop(BrokerStore::open(&paths.final_path).unwrap());
            let store = BrokerStore::open_in_repo(repo_root).unwrap();
            let base = capture_identity_base(repo_root, &paths.final_path).unwrap();
            let digest = "c3".repeat(32);
            let confirmation = LegacyRepositoryRootConfirmation {
                repository_root: base.repository_root,
                git_common_dir: base.git_common_dir,
                repository_key: base.repository_key,
                broker_db_path: base.broker_db_path,
                worktree_root: repo_root.join(".worktrees"),
                layout: RepositoryWorktreeRootLayout::DirectRoot,
                source: crate::broker::WorktreeRootSource::LibraryOverride,
                plan_digest: digest.clone(),
                confirmed_digest: digest,
                parent_identity_json: r#"{"device":1,"inode":2}"#.to_owned(),
                worktree_identity_json: r#"{"device":1,"inode":3}"#.to_owned(),
            };
            (paths, store, confirmation)
        }

        fn bind_legacy_database(repo_root: &Path) -> (DbPaths, BrokerStore) {
            let (paths, mut store, confirmation) = prepare_legacy_database(repo_root);
            fs::set_permissions(&paths.final_path, fs::Permissions::from_mode(0o644)).unwrap();
            store
                .bind_legacy_repository_worktree(&confirmation)
                .unwrap();
            (paths, store)
        }

        #[test]
        fn explicitly_bound_legacy_database_reopens_without_a_fresh_nonce() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, store) = bind_legacy_database(repo.path());
            let binding = store.repository_worktree_binding().unwrap();
            assert_eq!(binding.state, RepositoryWorktreeBindingState::Bound);
            assert_eq!(
                binding.origin,
                Some(RepositoryWorktreeBindingOrigin::Legacy)
            );
            assert_eq!(binding.bootstrap_nonce, None);
            drop(store);

            let reopened = open_in_repo(repo.path(), &paths.logical_path)
                .expect("a confirmed legacy binding must reopen with its durable identity");
            let binding = reopened.repository_worktree_binding().unwrap();
            assert_eq!(binding.state, RepositoryWorktreeBindingState::Bound);
            assert_eq!(
                binding.origin,
                Some(RepositoryWorktreeBindingOrigin::Legacy)
            );
            assert_eq!(binding.bootstrap_nonce, None);
        }

        #[test]
        fn moved_bound_repository_marker_cannot_rebind_the_database() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, store) = bind_legacy_database(repo.path());
            drop(store);
            let original_root = repo.path().to_path_buf();
            let moved_root = original_root.with_extension("moved");
            fs::rename(&original_root, &moved_root).unwrap();
            let moved_database = moved_root.join(".aethyme/broker.db");
            let database_before = fs::read(&moved_database).unwrap();

            let error = match open_in_repo(&moved_root, &moved_database) {
                Ok(_) => {
                    panic!("a moved Git common directory must not inherit a bound repository UUID")
                }
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            assert_eq!(fs::read(&moved_database).unwrap(), database_before);
            fs::remove_dir_all(moved_root).unwrap();
            let _ = paths;
        }

        #[test]
        fn bound_repository_refuses_when_its_stable_uuid_marker_is_deleted() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, store) = bind_legacy_database(repo.path());
            drop(store);
            let marker = repo.path().join(".git/aethyme-repository-uuid");
            assert!(marker.is_file());
            let database_before = fs::read(&paths.final_path).unwrap();
            fs::remove_file(&marker).unwrap();

            let error = match open_in_repo(repo.path(), &paths.logical_path) {
                Ok(_) => panic!("a bound repository with a missing UUID marker must refuse"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            assert!(
                !marker.exists(),
                "ordinary open must not repair a missing marker"
            );
            assert_eq!(fs::read(&paths.final_path).unwrap(), database_before);
        }

        #[test]
        fn legacy_binding_refuses_group_world_writable_database_before_transition() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, mut store, confirmation) = prepare_legacy_database(repo.path());
            let binding_before = store.repository_worktree_binding().unwrap();
            fs::set_permissions(&paths.final_path, fs::Permissions::from_mode(0o666)).unwrap();

            let error = store
                .bind_legacy_repository_worktree(&confirmation)
                .expect_err("a writable legacy database must not become bound");
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(message)
                    if message.contains("non-group/world-writable regular file")
            ));
            let binding = store.repository_worktree_binding().unwrap();
            assert_eq!(binding.state, RepositoryWorktreeBindingState::LegacyUnbound);
            assert_eq!(
                binding.origin,
                Some(RepositoryWorktreeBindingOrigin::Legacy)
            );
            assert_eq!(
                binding, binding_before,
                "refusal must leave the binding unchanged"
            );
            assert_eq!(binding.bootstrap_nonce, None);
        }

        #[test]
        fn bound_legacy_database_refuses_group_world_writable_mode_on_reopen() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, store) = bind_legacy_database(repo.path());
            drop(store);
            fs::set_permissions(&paths.final_path, fs::Permissions::from_mode(0o666)).unwrap();

            let error = match open_in_repo(repo.path(), &paths.logical_path) {
                Ok(_) => panic!("a group/world-writable bound legacy database must refuse"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(message)
                    if message.contains("non-group/world-writable regular file")
            ));
        }

        #[test]
        fn fresh_database_with_legacy_readable_mode_still_refuses() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let database = repo.path().join(".aethyme/broker.db");
            let store = open_in_repo(repo.path(), &database).unwrap();
            let binding = store.repository_worktree_binding().unwrap();
            assert_eq!(binding.origin, Some(RepositoryWorktreeBindingOrigin::Fresh));
            assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
            drop(store);
            fs::set_permissions(&database, fs::Permissions::from_mode(0o644)).unwrap();

            let error = match open_in_repo(repo.path(), &database) {
                Ok(_) => panic!("a Fresh database must retain its private-file requirement"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(message)
                    if message.contains("owned private regular file")
            ));
        }

        #[test]
        fn a_second_repository_sharing_a_bound_legacy_database_starts_unbound() {
            let repo = tempfile::tempdir().unwrap();
            let other_repo = tempfile::tempdir().unwrap();
            let (paths, store) = bind_legacy_database(repo.path());
            let original_binding = store.repository_worktree_binding().unwrap();
            drop(store);
            init_repository(other_repo.path());

            // A shared override may live under another checkout. Mirror the
            // repository-scoped store opener without mutating process env.
            let scope =
                RepositoryBindingScope::capture(other_repo.path(), &paths.logical_path).unwrap();
            let mut other = open_in_repo(other_repo.path(), &paths.logical_path)
                .expect("a distinct repository may share this database");
            other.binding_scope = Some(scope.clone());
            other.ensure_repository_binding_scope().unwrap();
            let other_binding = other.repository_worktree_binding().unwrap();
            assert_ne!(other_binding.binding_id, original_binding.binding_id);
            assert_eq!(
                other_binding.state,
                RepositoryWorktreeBindingState::LegacyUnbound
            );
            assert_eq!(
                other_binding.origin,
                Some(RepositoryWorktreeBindingOrigin::Legacy)
            );
            assert_eq!(other_binding.git_common_dir, Some(scope.git_common_dir));
            assert_eq!(other_binding.worktree_root, None);
            assert_eq!(other_binding.root_layout, None);
            assert_eq!(other_binding.root_source, None);
            assert_eq!(other_binding.bootstrap_nonce, None);
            drop(other);

            let reopened = open_in_repo(repo.path(), &paths.logical_path).unwrap();
            assert_eq!(
                reopened.repository_worktree_binding().unwrap(),
                original_binding,
                "registering another repository must preserve the original binding"
            );
        }

        #[test]
        fn crash_after_durable_final_link_replays_verified_publication() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, _base, verified) = create_verified_stage(repo.path());

            fs::hard_link(&paths.stage_path, &paths.final_path).unwrap();
            sync_directory(&paths.parent_path, paths.parent_identity).unwrap();
            let stage = fs::symlink_metadata(&paths.stage_path).unwrap();
            let final_file = fs::symlink_metadata(&paths.final_path).unwrap();
            assert!(same_inode(&stage, &final_file));
            assert_eq!(stage.nlink(), 2);

            let store = open_in_repo(repo.path(), &paths.logical_path).unwrap();
            assert!(
                !paths.stage_path.exists(),
                "verified replay clears its stage link"
            );
            let binding = store.repository_worktree_binding().unwrap();
            assert_eq!(binding.bootstrap_nonce, verified.identity.bootstrap_nonce);
            assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
            let final_meta = fs::symlink_metadata(&paths.final_path).unwrap();
            assert_eq!(final_meta.nlink(), 1);
        }

        #[test]
        fn crash_before_final_link_replays_the_verified_private_stage() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, _base, verified) = create_verified_stage(repo.path());
            assert!(!paths.final_path.exists());
            assert!(paths.stage_path.exists());

            let store = open_in_repo(repo.path(), &paths.logical_path).unwrap();
            let binding = store.repository_worktree_binding().unwrap();
            assert_eq!(binding.bootstrap_nonce, verified.identity.bootstrap_nonce);
            assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
            assert!(!paths.stage_path.exists());
            assert_eq!(fs::symlink_metadata(&paths.final_path).unwrap().nlink(), 1);
        }

        #[test]
        fn default_parent_is_created_but_absent_override_parent_is_refused() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let requested_db_path = repo.path().join(".aethyme/broker.db");
            assert!(!requested_db_path.parent().unwrap().exists());

            let store = open_in_repo(repo.path(), &requested_db_path).unwrap();
            assert!(requested_db_path.parent().unwrap().is_dir());
            assert_eq!(
                store.repository_worktree_binding().unwrap().state,
                RepositoryWorktreeBindingState::FreshUnbound
            );
            drop(store);

            let missing_override_parent = repo.path().join("external-broker-state");
            let error = match open_in_repo(repo.path(), &missing_override_parent.join("broker.db"))
            {
                Ok(_) => panic!("an absent override parent must be refused"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            assert!(!missing_override_parent.exists());
        }

        #[test]
        fn existing_fresh_open_waits_for_the_bootstrap_lock() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let requested_db_path = repo.path().join(".aethyme/broker.db");
            let store = open_in_repo(repo.path(), &requested_db_path).unwrap();
            assert_eq!(
                store.repository_worktree_binding().unwrap().state,
                RepositoryWorktreeBindingState::FreshUnbound
            );
            drop(store);

            let paths = prepare_paths(repo.path(), &requested_db_path).unwrap();
            let lock = acquire_bootstrap_lock(&paths).unwrap();
            let repo_root = repo.path().to_path_buf();
            let db_path = paths.logical_path.clone();
            let (started_sender, started_receiver) = std::sync::mpsc::channel();
            let (sender, receiver) = std::sync::mpsc::channel();
            let opener = thread::spawn(move || {
                started_sender.send(()).unwrap();
                let result = open_in_repo(&repo_root, &db_path)
                    .and_then(|store| store.repository_worktree_binding())
                    .map(|binding| binding.state)
                    .map_err(|error| error.to_string());
                sender.send(result).unwrap();
            });

            started_receiver
                .recv_timeout(Duration::from_secs(1))
                .unwrap();
            assert!(matches!(
                receiver.recv_timeout(Duration::from_millis(100)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            drop(lock);
            assert_eq!(
                receiver
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .unwrap(),
                RepositoryWorktreeBindingState::FreshUnbound
            );
            opener.join().unwrap();
        }

        #[test]
        fn existing_fresh_open_rereads_identity_after_acquiring_the_lock() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let requested_db_path = repo.path().join(".aethyme/broker.db");
            let store = open_in_repo(repo.path(), &requested_db_path).unwrap();
            drop(store);

            let paths = prepare_paths(repo.path(), &requested_db_path).unwrap();
            let header = read_header(&paths).unwrap();
            assert!(header.binding.as_ref().is_some_and(|binding| {
                binding.state == RepositoryWorktreeBindingState::FreshUnbound
            }));
            let lock = acquire_bootstrap_lock(&paths).unwrap();
            let connection = Connection::open(&paths.final_path).unwrap();
            connection
                .execute(
                    "UPDATE repository_worktree_binding SET origin = 'legacy' WHERE binding_id = 1",
                    [],
                )
                .unwrap();
            drop(connection);

            let error = match open_existing_locked(repo.path(), &paths, true) {
                Ok(_) => panic!("a changed fresh identity must be refused"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            drop(lock);
        }

        #[test]
        fn sidecar_metadata_diagnostics_identify_each_refusal_predicate() {
            let regular_file_type = u32::try_from(u64::from(libc::S_IFREG))
                .expect("regular file type fits in ProbeMetadata");
            let symlink_file_type = u32::try_from(u64::from(libc::S_IFLNK))
                .expect("symlink file type fits in ProbeMetadata");
            let regular_mode = regular_file_type | 0o600;
            let baseline = ProbeMetadata {
                device: 1,
                inode: 2,
                size: 0,
                links: 1,
                uid: effective_uid(),
                mode: regular_mode,
            };
            let cases = [
                (
                    ProbeMetadata {
                        mode: symlink_file_type | 0o600,
                        ..baseline
                    },
                    SidecarMetadataViolation::NotRegularFile,
                    "not a regular file",
                ),
                (
                    ProbeMetadata {
                        uid: effective_uid().wrapping_add(1),
                        ..baseline
                    },
                    SidecarMetadataViolation::WrongOwner,
                    "not owned by the effective user",
                ),
                (
                    ProbeMetadata {
                        links: 0,
                        ..baseline
                    },
                    SidecarMetadataViolation::ZeroLinks,
                    "has zero links",
                ),
                (
                    ProbeMetadata {
                        links: 2,
                        ..baseline
                    },
                    SidecarMetadataViolation::MultipleLinks,
                    "has multiple links",
                ),
                (
                    ProbeMetadata {
                        mode: regular_mode | 0o020,
                        ..baseline
                    },
                    SidecarMetadataViolation::GroupWritable,
                    "is group-writable",
                ),
                (
                    ProbeMetadata {
                        mode: regular_mode | 0o002,
                        ..baseline
                    },
                    SidecarMetadataViolation::WorldWritable,
                    "is world-writable",
                ),
            ];
            for (metadata, expected, description) in cases {
                assert_eq!(sidecar_metadata_violation(&metadata), Some(expected));
                assert_eq!(expected.description(), description);
            }

            let mut changed_identity = file_identity(&baseline);
            changed_identity.inode = changed_identity.inode.wrapping_add(1);
            assert_eq!(
                sidecar_snapshot_violation(&baseline, changed_identity),
                Some(SidecarMetadataViolation::IdentityChanged)
            );
            assert_eq!(
                SidecarMetadataViolation::IdentityChanged.description(),
                "identity changed from the lstat snapshot"
            );

            let path = Path::new("broker.db-wal");
            for (stage, prefix) in [
                (
                    SidecarCheckStage::Lstat,
                    "SQLite sidecar is not an owned, non-group/world-writable regular file with one link:",
                ),
                (
                    SidecarCheckStage::Opened,
                    "SQLite sidecar changed while opening:",
                ),
                (
                    SidecarCheckStage::Named,
                    "SQLite sidecar name changed while opening:",
                ),
            ] {
                let message =
                    sidecar_check_refusal(stage, path, SidecarMetadataViolation::MultipleLinks)
                        .to_string();
                assert!(message.contains(prefix), "stage prefix changed: {message}");
                assert!(message.contains("broker.db-wal"));
                assert!(message.contains("reason: has multiple links"));
            }
        }

        #[test]
        fn regular_existing_wal_sidecars_are_accepted() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let db_path = repo.path().join(".aethyme/broker.db");
            let store = open_in_repo(repo.path(), &db_path).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO meta (key, value) VALUES ('test.wal_sidecar', 'present')",
                    [],
                )
                .unwrap();
            let paths = prepare_paths(repo.path(), &db_path).unwrap();
            let wal_path = append_suffix(&paths.final_path, "-wal");
            assert!(wal_path.is_file(), "the open connection retains its WAL");
            check_existing_sidecars(&paths, &paths.final_path).unwrap();

            let original_mode = fs::metadata(&wal_path).unwrap().permissions().mode() & 0o7777;
            for (added_mode, expected_reason) in [
                (0o020, "reason: is group-writable"),
                (0o002, "reason: is world-writable"),
            ] {
                fs::set_permissions(
                    &wal_path,
                    fs::Permissions::from_mode(original_mode | added_mode),
                )
                .unwrap();
                let error = check_existing_sidecars(&paths, &paths.final_path)
                    .expect_err("a writable SQLite sidecar must retain its refusal");
                assert!(
                    error.to_string().contains(expected_reason),
                    "unexpected writable-sidecar refusal: {error}"
                );
                fs::set_permissions(&wal_path, fs::Permissions::from_mode(original_mode)).unwrap();
                check_existing_sidecars(&paths, &paths.final_path)
                    .expect("restoring the original permissions restores sidecar acceptance");
            }

            let reopened = open_in_repo(repo.path(), &db_path).unwrap();
            assert_eq!(
                reopened.repository_worktree_binding().unwrap().state,
                RepositoryWorktreeBindingState::FreshUnbound
            );
            assert!(wal_path.is_file());
            drop(reopened);
            drop(store);
        }

        /// SQLite unlinks the WAL and SHM files when the last connection
        /// closes, so another process can see either one disappear at any step
        /// of the check. That is not an unsafe sidecar.
        #[test]
        fn a_sidecar_removed_by_the_last_connection_is_not_refused() {
            const CHURN_DB: &str = "AETHYME_TEST_SIDECAR_CHURN_DB";
            // Re-executed below as the other process. It has to be another
            // process: SQLite retains descriptors on files its own process has
            // open, which is not what a concurrent broker command looks like.
            if let Some(db) = std::env::var_os(CHURN_DB) {
                loop {
                    let connection = rusqlite::Connection::open(&db).unwrap();
                    connection
                        .execute_batch(
                            "PRAGMA journal_mode = WAL; \
                             INSERT OR REPLACE INTO meta (key, value) VALUES ('test.churn', 'x');",
                        )
                        .unwrap();
                }
            }
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let db_path = repo.path().join(".aethyme/broker.db");
            drop(open_in_repo(repo.path(), &db_path).unwrap());
            let paths = prepare_paths(repo.path(), &db_path).unwrap();
            let mut churn = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::fresh_database::unix::tests::a_sidecar_removed_by_the_last_connection_is_not_refused",
            ])
            .env(CHURN_DB, &paths.final_path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut checks = 0_u64;
            let mut refused = None;
            while std::time::Instant::now() < deadline && refused.is_none() {
                checks += 1;
                refused = check_existing_sidecars(&paths, &paths.final_path).err();
            }
            churn.kill().unwrap();
            churn.wait().unwrap();
            assert!(
                refused.is_none(),
                "refused after {checks} checks: {}",
                refused.unwrap()
            );
        }

        #[test]
        fn symlink_sidecar_is_refused_before_sqlite_opens_the_database() {
            use std::os::unix::fs::symlink;

            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let db_path = repo.path().join(".aethyme/broker.db");
            drop(open_in_repo(repo.path(), &db_path).unwrap());
            let paths = prepare_paths(repo.path(), &db_path).unwrap();
            let sentinel = paths.parent_path.join("sidecar-sentinel");
            fs::write(&sentinel, b"preserve this file").unwrap();
            let sentinel_before = fs::read(&sentinel).unwrap();
            let database_before = fs::read(&paths.final_path).unwrap();
            let wal_path = append_suffix(&paths.final_path, "-wal");
            symlink(&sentinel, &wal_path).unwrap();

            let error = match open_in_repo(repo.path(), &db_path) {
                Ok(_) => panic!("a symlink SQLite sidecar must be refused"),
                Err(error) => error,
            };
            assert!(matches!(
                &error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            assert!(error.to_string().contains("reason: not a regular file"));
            assert_eq!(fs::read(&sentinel).unwrap(), sentinel_before);
            assert_eq!(fs::read(&paths.final_path).unwrap(), database_before);
            assert!(
                fs::symlink_metadata(&wal_path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }

        #[test]
        fn multiply_linked_sidecar_is_refused_before_database_open() {
            let repo = tempfile::tempdir().unwrap();
            init_repository(repo.path());
            let db_path = repo.path().join(".aethyme/broker.db");
            drop(open_in_repo(repo.path(), &db_path).unwrap());
            let paths = prepare_paths(repo.path(), &db_path).unwrap();
            let sentinel = paths.parent_path.join("sidecar-sentinel");
            fs::write(&sentinel, b"preserve this file").unwrap();
            let sentinel_before = fs::read(&sentinel).unwrap();
            let database_before = fs::read(&paths.final_path).unwrap();
            let wal_path = append_suffix(&paths.final_path, "-wal");
            fs::hard_link(&sentinel, &wal_path).unwrap();
            assert_eq!(fs::symlink_metadata(&wal_path).unwrap().nlink(), 2);

            let error = match open_in_repo(repo.path(), &db_path) {
                Ok(_) => panic!("a multiply-linked SQLite sidecar must be refused"),
                Err(error) => error,
            };
            assert!(matches!(
                &error,
                BrokerError::InvalidRepositoryWorktreeBinding(_)
            ));
            assert!(error.to_string().contains("with one link:"));
            assert!(error.to_string().contains("reason: has multiple links"));
            assert_eq!(fs::read(&sentinel).unwrap(), sentinel_before);
            assert_eq!(fs::read(&paths.final_path).unwrap(), database_before);
            assert_eq!(fs::symlink_metadata(&wal_path).unwrap().nlink(), 2);
        }

        #[test]
        fn legacy_final_collision_refuses_and_preserves_both_database_files() {
            let repo = tempfile::tempdir().unwrap();
            let (paths, base, verified) = create_verified_stage(repo.path());

            let legacy = BrokerStore::open(&paths.final_path).unwrap();
            assert_eq!(
                legacy.repository_worktree_binding().unwrap().state,
                RepositoryWorktreeBindingState::LegacyUnbound
            );
            drop(legacy);
            let final_before = fs::read(&paths.final_path).unwrap();
            let stage_before = fs::read(&paths.stage_path).unwrap();
            assert!(read_header(&paths).unwrap().binding.is_some_and(|binding| {
                binding.state == RepositoryWorktreeBindingState::LegacyUnbound
            }));

            let publish_error = match publish_verified_stage(&paths, &base, &verified) {
                Ok(_) => panic!("a legacy final-name collision must be refused"),
                Err(error) => error,
            };
            let replay_error = match open_in_repo(repo.path(), &paths.logical_path) {
                Ok(_) => panic!("a legacy final-name collision must be refused on retry"),
                Err(error) => error,
            };
            for error in [publish_error, replay_error] {
                assert!(matches!(
                    error,
                    BrokerError::InvalidRepositoryWorktreeBinding(_)
                ));
                assert_eq!(fs::read(&paths.final_path).unwrap(), final_before);
                assert_eq!(fs::read(&paths.stage_path).unwrap(), stage_before);
            }
        }
    }
}

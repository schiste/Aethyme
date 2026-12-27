//! Cooperative Local incident response for sensitive retained content.
//!
//! A project-wide tombstone is written outside the restorable collaboration
//! database before any managed bytes are removed. The tombstone blocks reads
//! and new captures permanently. Managed CAS/spool files and indexed SQLite
//! rows can then be purged under the archive and response barriers. External
//! exports, Git copies, backups, process memory, and filesystem snapshots are
//! reported as residuals; this is not a universal erasure claim.

use crate::collaboration_state::{CollaborationStateError, CollaborationStore, sync_directory};
use crate::file_lock::open_lock_file;
use aethyme_contracts::experimental_v0::RecordId;
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

mod availability;
mod collect;
mod control_paths;
mod database_clear;
mod database_inventory;
mod delete_copies;
mod delete_files;
mod delete_views;
mod inventory;
mod items;
mod lock_files;
mod marker;
mod purge;
mod quarantine;
mod reason;
mod request;
mod response_guard;
mod response_holds;
mod response_use;
mod status;
mod view_groups;
mod view_holds;
mod view_read;
mod view_release;
mod view_scan;
mod view_state;

pub use availability::ensure_available;
use availability::ensure_available_at;
use availability::now_ms;
use availability::valid_label;
use collect::collect_managed_copy_tree;
use collect::collect_tree;
use collect::empty_unheld_control_lock;
use collect::managed_copy_directory_digest;
use control_paths::capture_lock_control_paths;
use control_paths::capture_notice_ingress_lock_control_path;
use control_paths::is_directory_item;
use control_paths::is_managed_copy_tree_item;
use database_clear::clear_managed_database;
use database_inventory::database_inventory;
use database_inventory::external_exports;
use database_inventory::inventory_digest;
use delete_copies::delete_managed_copy_directories;
use delete_files::delete_view_directory;
use delete_files::delete_view_file;
use delete_files::set_inventory_item_deleted;
use delete_views::delete_inventory_item;
use delete_views::delete_view_group;
use delete_views::delete_views_root;
use inventory::prepare_inventory;
use inventory::safe_managed_path;
use items::DatabaseItem;
use items::ExportItem;
use items::collect_view_tree;
use items::directory_item_path;
use items::quote_identifier;
use lock_files::marker_path;
use lock_files::open_existing_response_lock_read_only;
use lock_files::open_response_lock;
use lock_files::open_response_lock_at;
use marker::read_marker;
use marker::read_marker_at;
pub(crate) use marker::tombstone_present_for_project_dir;
pub(crate) use marker::try_response_exclusive;
pub use purge::purge;
use quarantine::nonnegative_u64;
pub use quarantine::quarantine;
use reason::lock_path;
use reason::lock_path_for_project_dir;
use reason::marker_path_for_project_dir;
use request::create_marker;
use request::operator_uid;
use request::request_digest;
pub(crate) use response_holds::response_use_for_project_dir;
pub(crate) use response_holds::response_use_for_view_hold_release;
pub(crate) use response_holds::try_response_use;
pub use response_use::response_use;
pub(crate) use response_use::response_use_read_only;
use status::add_residual;
use status::marker_for_incident;
pub use status::status;
use view_groups::LockedViewPin;
use view_groups::ViewBlock;
use view_groups::ViewGroup;
use view_groups::validate_view_inventory;
use view_groups::view_groups;
#[cfg(test)]
use view_holds::hold_filename;
use view_holds::hold_state;
#[cfg(unix)]
use view_holds::open_and_lock_view_pin;
#[cfg(not(unix))]
use view_holds::open_and_lock_view_pin;
#[cfg(unix)]
use view_read::read_bounded_regular_file;
#[cfg(not(unix))]
use view_read::read_bounded_regular_file;
use view_release::FileItem;
use view_release::hash_file;
pub(crate) use view_release::record_released_view_hold;
use view_release::unresolved_work;
use view_scan::actual_view_matches_inventory;
use view_scan::scan_view_tree;
#[cfg(unix)]
use view_scan::strict_current_generation;
#[cfg(not(unix))]
use view_scan::strict_current_generation;
use view_state::has_prior_view_refusal;
use view_state::record_view_block;
use view_state::view_item_states;

const MARKER_NAME: &str = "sensitive-response.json";

const MAX_MARKER_BYTES: usize = 16 * 1024;

const SCOPE_KIND: &str = "project";

const CAPTURE_NOTICE_INGRESS_LOCK_PATH: &str = "spool/capture-notice-ingress.lock";

#[cfg(test)]
thread_local! {
    static INTERRUPT_AFTER_MANAGED_TABLE_DELETE: Cell<bool> = const { Cell::new(false) };
}

/// Remove only schema-24 administrative-response tables from a synthetic
/// pre-24 database used by historical-migration tests. Production migrations
/// remain responsible for creating these tables on open.
#[cfg(test)]
pub(crate) fn drop_sensitive_response_tables_for_legacy_fixture(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    connection.execute_batch(
        "DROP TABLE IF EXISTS local_sensitive_table_inventory;
         DROP TABLE IF EXISTS local_sensitive_residuals;
         DROP TABLE IF EXISTS local_sensitive_items;
         DROP TABLE IF EXISTS local_sensitive_exports;
         DROP TABLE IF EXISTS local_sensitive_incidents;",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    SuspectedTestSecretExposure,
    MisroutedContext,
    OperatorRequestedPurge,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u32,
    project_key: String,
    incident_id: String,
    issuer_label: String,
    operator_uid: u32,
    authority_epoch: String,
    scope_kind: String,
    scope_id: String,
    reason_code: ReasonCode,
    request_digest: String,
    created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IncidentStatus {
    pub incident_id: String,
    pub scope: String,
    pub state: String,
    pub request_digest: String,
    pub managed_inventory_digest: Option<String>,
    pub database_cleanup_completed_ms: Option<i64>,
    pub managed_cleanup_complete: bool,
    pub items: Vec<ItemStatus>,
    pub database_tables: Vec<TableStatus>,
    pub external_exports: Vec<ExportStatus>,
    pub residuals: Vec<ResidualStatus>,
    pub limitations: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableStatus {
    pub table: String,
    pub row_count: u64,
    pub bytes: u64,
    pub sha256: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportStatus {
    pub path: String,
    pub kind: String,
    pub sha256: String,
    pub bytes: u64,
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemStatus {
    pub path: String,
    pub kind: String,
    pub sha256: String,
    pub bytes: u64,
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResidualStatus {
    pub code: String,
    pub path: String,
    pub permanence: String,
    pub resolved_ms: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum SensitiveError {
    #[error("Local content is permanently quarantined by a sensitive-response tombstone")]
    Quarantined,
    #[error("incident scope, confirmation, or authority does not match the recorded request")]
    Mismatch,
    #[error("the project must be frozen at the exact current authority epoch first")]
    NotFrozen,
    #[error(
        "content readers, writers, or reclamation are still active; the project remains quarantined"
    )]
    Busy,
    #[error("an unresolved or unknown Local job remains; the project stays quarantined")]
    UnknownWork,
    #[error("unclassified managed files remain; the project stays quarantined")]
    UnclassifiedFiles,
    #[error("sensitive-response state is invalid: {0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    State(#[from] CollaborationStateError),
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error(transparent)]
    Gc(#[from] crate::collaboration_gc::GcError),
}

// The response lock is shared by all content readers/writers and exclusive
// during purge. Reentrant sharing avoids opening the same flock twice when a
// high-level retrieval calls a checked archive primitive. !Send keeps the
// thread-local reentrancy count sound.
struct SharedLockState {
    _file: File,
    count: Cell<usize>,
}

thread_local! {
    static RESPONSE_READERS: RefCell<BTreeMap<PathBuf, Rc<SharedLockState>>> = const { RefCell::new(BTreeMap::new()) };
}

pub struct ResponseUse {
    path: PathBuf,
    state: Rc<SharedLockState>,
    _not_send: PhantomData<Rc<()>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PurgeOutcome {
    pub status: IncidentStatus,
    pub completed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Another test thread can fork while a lock descriptor is open; its Git
    // child briefly inherits that descriptor until exec. Retry only transient
    // contention, leaving every semantic error and production refusal intact.
    fn purge_after_transient_contention(
        store: &mut CollaborationStore,
        incident_id: &str,
        confirmation: &str,
    ) -> Result<PurgeOutcome, SensitiveError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match super::purge(store, incident_id, confirmation) {
                Err(SensitiveError::Busy) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => return result,
            }
        }
    }

    struct ResetDatabaseCleanupInterruption;

    impl Drop for ResetDatabaseCleanupInterruption {
        fn drop(&mut self) {
            INTERRUPT_AFTER_MANAGED_TABLE_DELETE.with(|interrupt| interrupt.set(false));
        }
    }

    fn complete_fixture_wave(fixture: &mut crate::local_generation::tests::Fixture) {
        let binding = crate::local_acceptance::load(&fixture.v.f.store, &fixture.binding).unwrap();
        let intent_id = RecordId::parse(&binding.spec().intent).unwrap();
        let intent = crate::local_source_transport::load(&fixture.v.f.store, &intent_id).unwrap();
        let wave_id = RecordId::parse(&intent.spec.wave).unwrap();
        let grant = crate::local_acceptance::qualify(
            &mut fixture.v.f.store,
            &fixture.v.owner,
            &mut fixture.broker,
            &fixture.carrier,
            &fixture.binding,
            &fixture.v.execution,
            &fixture.v.artifact,
            &fixture.v.permit,
            &fixture.evidence,
        )
        .unwrap();
        crate::local_controller::complete(
            &mut fixture.v.f.store,
            &fixture.v.owner,
            &mut fixture.broker,
            &fixture.carrier,
            &wave_id,
            &grant,
        )
        .unwrap();
    }

    fn insert_purging_incident(store: &mut CollaborationStore, incident_id: &str) {
        let project_key = store.project().as_str().to_owned();
        let created_ms = now_ms();
        store
            .connection()
            .execute(
                "INSERT INTO local_sensitive_incidents
                 (id,project_key,issuer_label,operator_uid,authority_epoch,scope_kind,scope_id,
                  reason_code,request_digest,state,created_ms,updated_ms)
                 VALUES (?1,?2,'test-operator',0,'test-epoch','project',?2,
                         'operator_requested_purge',?3,'purging',?4,?4)",
                rusqlite::params![incident_id, project_key, "0".repeat(64), created_ms],
            )
            .unwrap();
    }

    #[test]
    fn interrupted_database_cleanup_does_not_publish_early_completion_receipt() {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        complete_fixture_wave(&mut fixture);
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository,
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        assert!(matches!(
            capture::capture(&mut fixture.v.f.store, &capture_request).unwrap(),
            capture::CaptureOutcome::Acknowledged(_)
        ));

        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 managed database cleanup interruption control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(b"t56-managed-database-cleanup-interruption").hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();

        let _reset = ResetDatabaseCleanupInterruption;
        INTERRUPT_AFTER_MANAGED_TABLE_DELETE.with(|interrupt| {
            assert!(
                !interrupt.replace(true),
                "stale cleanup interruption control"
            );
        });
        let interrupted =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest);
        assert!(matches!(
            interrupted,
            Err(SensitiveError::Invalid(ref message))
                if message == "injected interruption after managed table deletion"
        ));

        let interrupted_status = status(store, &incident_id).unwrap();
        assert_eq!(interrupted_status.database_cleanup_completed_ms, None);
        assert!(!interrupted_status.managed_cleanup_complete);
        assert!(interrupted_status.residuals.iter().any(|residual| {
            residual.code == "capture_notice_ingress_lock_control"
                && residual.path == CAPTURE_NOTICE_INGRESS_LOCK_PATH
                && residual.permanence == "unmanaged"
        }));
        let object_items = interrupted_status
            .items
            .iter()
            .filter(|item| item.path.starts_with("objects/"))
            .collect::<Vec<_>>();
        assert!(!object_items.is_empty());
        assert!(
            object_items.iter().all(|item| item.state == "deleted"),
            "archive object files must be removed before this database interruption"
        );
        assert!(!interrupted_status.database_tables.is_empty());
        assert!(
            interrupted_status
                .database_tables
                .iter()
                .all(|table| table.state == "pending"),
            "database cleanup inventory must remain pending until its receipt"
        );
        let remaining_waves: i64 = store
            .read_connection()
            .query_row("SELECT count(*) FROM local_waves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_waves, 0);

        let retried =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(retried.status.database_cleanup_completed_ms.is_some());
        assert!(retried.status.managed_cleanup_complete);
    }

    #[cfg(unix)]
    #[test]
    fn capture_notice_ingress_lock_control_accepts_only_empty_unheld_file() {
        let root = tempfile::tempdir().unwrap();
        let spool = root.path().join("spool");
        std::fs::create_dir(&spool).unwrap();
        let lock = spool.join("capture-notice-ingress.lock");
        std::fs::write(&lock, b"").unwrap();

        assert!(capture_notice_ingress_lock_control_path(root.path()).unwrap());
        assert_eq!(std::fs::read(&lock).unwrap(), b"");
    }

    #[test]
    fn capture_notice_ingress_lock_control_refuses_nonempty_file() {
        let root = tempfile::tempdir().unwrap();
        let spool = root.path().join("spool");
        std::fs::create_dir(&spool).unwrap();
        let lock = spool.join("capture-notice-ingress.lock");
        std::fs::write(&lock, b"unclassified bytes").unwrap();

        assert!(capture_notice_ingress_lock_control_path(root.path()).is_err());
        assert_eq!(std::fs::read(&lock).unwrap(), b"unclassified bytes");
    }

    #[cfg(unix)]
    #[test]
    fn capture_notice_ingress_lock_control_refuses_held_file_then_retries_after_release() {
        let root = tempfile::tempdir().unwrap();
        let spool = root.path().join("spool");
        std::fs::create_dir(&spool).unwrap();
        let lock = spool.join("capture-notice-ingress.lock");
        std::fs::write(&lock, b"").unwrap();

        let held = crate::file_lock::ExclusiveFileLock::acquire(
            crate::file_lock::open_lock_file(&lock).unwrap(),
        )
        .unwrap();
        assert!(capture_notice_ingress_lock_control_path(root.path()).is_err());

        drop(held);
        assert!(capture_notice_ingress_lock_control_path(root.path()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn capture_notice_ingress_lock_control_refuses_symlink_without_following() {
        let root = tempfile::tempdir().unwrap();
        let spool = root.path().join("spool");
        std::fs::create_dir(&spool).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        std::fs::write(&sentinel, b"outside managed tree").unwrap();
        std::os::unix::fs::symlink(&sentinel, spool.join("capture-notice-ingress.lock")).unwrap();

        assert!(capture_notice_ingress_lock_control_path(root.path()).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside managed tree");
    }

    #[test]
    fn invalid_capture_notice_ingress_lock_blocks_database_cleanup() {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        complete_fixture_wave(&mut fixture);
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository,
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        assert!(matches!(
            capture::capture(&mut fixture.v.f.store, &capture_request).unwrap(),
            capture::CaptureOutcome::Acknowledged(_)
        ));

        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 invalid capture notice ingress lock control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(b"invalid-capture-notice-ingress-lock-control").hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();

        let lock = store.project_dir().join(CAPTURE_NOTICE_INGRESS_LOCK_PATH);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"unclassified bytes").unwrap();

        let refused =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!refused.completed);
        assert_eq!(refused.status.database_cleanup_completed_ms, None);
        assert!(!refused.status.managed_cleanup_complete);
        assert!(!refused.status.database_tables.is_empty());
        assert!(
            refused
                .status
                .database_tables
                .iter()
                .all(|table| table.state == "pending")
        );
        assert!(refused.status.residuals.iter().any(|residual| {
            residual.code == "unclassified_managed_path"
                && residual.path == CAPTURE_NOTICE_INGRESS_LOCK_PATH
                && residual.resolved_ms.is_none()
        }));
        assert_eq!(std::fs::read(&lock).unwrap(), b"unclassified bytes");
    }

    #[test]
    fn capture_lock_control_inventory_accepts_only_empty_root_and_closed_zero_byte_locks() {
        let root = tempfile::tempdir().unwrap();
        let capture_root = root.path().join("spool/capture");
        std::fs::create_dir_all(&capture_root).unwrap();
        assert_eq!(
            capture_lock_control_paths(root.path()).unwrap(),
            Some(vec!["spool/capture".into()])
        );

        let operation = "cap-0123456789abcdef0123456789abcdef";
        let lock = capture_root.join(format!("{operation}.lock"));
        std::fs::write(&lock, b"").unwrap();
        assert_eq!(
            capture_lock_control_paths(root.path()).unwrap(),
            Some(vec![
                "spool/capture".into(),
                format!("spool/capture/{operation}.lock")
            ])
        );
    }

    #[test]
    fn capture_lock_control_inventory_rejects_nonempty_lock_files() {
        let root = tempfile::tempdir().unwrap();
        let capture_root = root.path().join("spool/capture");
        std::fs::create_dir_all(&capture_root).unwrap();
        let lock = capture_root.join("cap-0123456789abcdef0123456789abcdef.lock");
        std::fs::write(&lock, b"unclassified bytes").unwrap();

        assert!(capture_lock_control_paths(root.path()).is_err());
        assert_eq!(std::fs::read(&lock).unwrap(), b"unclassified bytes");
    }

    #[test]
    fn capture_lock_control_inventory_refuses_held_lock_then_retries_after_release() {
        let root = tempfile::tempdir().unwrap();
        let capture_root = root.path().join("spool/capture");
        std::fs::create_dir_all(&capture_root).unwrap();
        let lock = capture_root.join("cap-0123456789abcdef0123456789abcdef.lock");
        std::fs::write(&lock, b"").unwrap();

        let held = crate::file_lock::ExclusiveFileLock::acquire(
            crate::file_lock::open_lock_file(&lock).unwrap(),
        )
        .unwrap();
        assert!(capture_lock_control_paths(root.path()).is_err());

        drop(held);
        assert!(capture_lock_control_paths(root.path()).is_ok());
    }

    #[test]
    fn capture_lock_control_inventory_rejects_unknown_children() {
        let root = tempfile::tempdir().unwrap();
        let capture_root = root.path().join("spool/capture");
        std::fs::create_dir_all(&capture_root).unwrap();
        std::fs::write(capture_root.join("notes"), b"").unwrap();

        assert!(capture_lock_control_paths(root.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn capture_lock_control_inventory_rejects_symlinked_lock_children() {
        let root = tempfile::tempdir().unwrap();
        let capture_root = root.path().join("spool/capture");
        std::fs::create_dir_all(&capture_root).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        std::fs::write(&sentinel, b"outside managed tree").unwrap();
        std::os::unix::fs::symlink(
            &sentinel,
            capture_root.join("cap-0123456789abcdef0123456789abcdef.lock"),
        )
        .unwrap();

        assert!(capture_lock_control_paths(root.path()).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside managed tree");
    }

    fn create_managed_copy_file(store: &CollaborationStore, relative_path: &str) {
        let path = store.project_dir().join(relative_path);
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        std::fs::write(&path, b"synthetic managed fixture bytes").unwrap();
    }

    fn register_deleted_managed_tree(
        store: &mut CollaborationStore,
        incident_id: &str,
    ) -> Vec<FileItem> {
        let mut items = Vec::new();
        let mut unknown = Vec::new();
        for root in [Path::new("generations"), Path::new("import-rehearsals")] {
            collect_managed_copy_tree(store, root, &mut items, &mut unknown).unwrap();
        }
        assert!(unknown.is_empty(), "unexpected fixture paths: {unknown:?}");
        items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        for item in &items {
            let state = if is_directory_item(&item.relative_path) {
                "pending"
            } else {
                std::fs::remove_file(store.project_dir().join(&item.relative_path)).unwrap();
                "deleted"
            };
            store
                .connection()
                .execute(
                    "INSERT INTO local_sensitive_items
                     (incident_id,relative_path,sha256,bytes,state)
                     VALUES (?1,?2,?3,?4,?5)",
                    rusqlite::params![
                        incident_id,
                        item.relative_path,
                        item.sha256,
                        item.bytes,
                        state
                    ],
                )
                .unwrap();
        }
        items
    }

    #[test]
    fn managed_copy_cleanup_recovers_partial_removal_and_cleans_generation_and_import_parents() {
        let mut fixture = crate::local_generation::tests::Fixture::new();
        let store = &mut fixture.v.f.store;
        let incident_id = format!("sha256:{}", "a".repeat(64));
        insert_purging_incident(store, &incident_id);
        create_managed_copy_file(store, "generations/t56-generation/source/src/file.txt");
        create_managed_copy_file(store, "import-rehearsals/t56-import/source/src/file.txt");
        std::fs::create_dir_all(
            store
                .project_dir()
                .join("generations/t56-generation/source/.git/objects/info"),
        )
        .unwrap();
        let inventory = register_deleted_managed_tree(store, &incident_id);
        // Model a restart after the deepest empty child was already removed.
        std::fs::remove_dir(
            store
                .project_dir()
                .join("generations/t56-generation/source/src"),
        )
        .unwrap();

        assert!(delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(!store.project_dir().join("generations").exists());
        assert!(!store.project_dir().join("import-rehearsals").exists());
        let pending: i64 = store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_sensitive_items
                 WHERE incident_id=?1 AND state='pending'",
                [&incident_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, 0);
    }

    #[test]
    fn managed_copy_cleanup_removes_inventory_of_empty_roots() {
        let mut fixture = crate::local_generation::tests::Fixture::new();
        let store = &mut fixture.v.f.store;
        let incident_id = format!("sha256:{}", "e".repeat(64));
        insert_purging_incident(store, &incident_id);
        std::fs::create_dir_all(store.project_dir().join("generations")).unwrap();
        std::fs::create_dir_all(store.project_dir().join("import-rehearsals")).unwrap();
        let inventory = register_deleted_managed_tree(store, &incident_id);

        assert_eq!(inventory.len(), 2);
        assert!(
            inventory
                .iter()
                .all(|item| is_directory_item(&item.relative_path))
        );
        assert!(delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(!store.project_dir().join("generations").exists());
        assert!(!store.project_dir().join("import-rehearsals").exists());
        let deleted: i64 = store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_sensitive_items
                 WHERE incident_id=?1 AND state='deleted'",
                [&incident_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(deleted, 2);
    }

    #[test]
    fn managed_copy_cleanup_preserves_and_records_an_untracked_entry_then_retries() {
        let mut fixture = crate::local_generation::tests::Fixture::new();
        let store = &mut fixture.v.f.store;
        let incident_id = format!("sha256:{}", "b".repeat(64));
        insert_purging_incident(store, &incident_id);
        create_managed_copy_file(store, "generations/t56-generation/source/src/file.txt");
        let inventory = register_deleted_managed_tree(store, &incident_id);
        let untracked = store
            .project_dir()
            .join("generations/t56-generation/source/untracked.txt");
        std::fs::write(&untracked, b"unclassified fixture entry").unwrap();

        assert!(!delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(untracked.exists());
        assert!(
            store
                .project_dir()
                .join("generations/t56-generation/source")
                .is_dir()
        );
        let residual: (String, Option<i64>) = store
            .read_connection()
            .query_row(
                "SELECT relative_path,resolved_ms FROM local_sensitive_residuals
                 WHERE incident_id=?1 AND code='unclassified_managed_path'",
                [&incident_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            residual,
            (
                "generations/t56-generation/source/untracked.txt".into(),
                None
            )
        );

        std::fs::remove_file(&untracked).unwrap();
        assert!(delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(!store.project_dir().join("generations").exists());
        let unresolved: bool = store
            .read_connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_sensitive_residuals
                 WHERE incident_id=?1 AND resolved_ms IS NULL)",
                [&incident_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(unresolved, "the unclassified incident remains incomplete");
    }

    #[test]
    fn managed_copy_cleanup_refuses_changed_directory_type_and_retries_after_restoration() {
        let mut fixture = crate::local_generation::tests::Fixture::new();
        let store = &mut fixture.v.f.store;
        let incident_id = format!("sha256:{}", "c".repeat(64));
        insert_purging_incident(store, &incident_id);
        create_managed_copy_file(store, "generations/t56-generation/source/nested/file.txt");
        let inventory = register_deleted_managed_tree(store, &incident_id);
        let changed = store
            .project_dir()
            .join("generations/t56-generation/source/nested");
        std::fs::remove_dir(&changed).unwrap();
        std::fs::write(&changed, b"changed type").unwrap();

        assert!(!delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(changed.is_file());
        assert_eq!(std::fs::read(&changed).unwrap(), b"changed type");

        std::fs::remove_file(&changed).unwrap();
        std::fs::create_dir(&changed).unwrap();
        assert!(delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(!store.project_dir().join("generations").exists());
        let unresolved: bool = store
            .read_connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_sensitive_residuals
                 WHERE incident_id=?1 AND resolved_ms IS NULL)",
                [&incident_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(unresolved, "the changed-type incident remains incomplete");
    }

    #[cfg(unix)]
    #[test]
    fn managed_copy_cleanup_refuses_symlink_without_following_and_retries_after_restoration() {
        let mut fixture = crate::local_generation::tests::Fixture::new();
        let store = &mut fixture.v.f.store;
        let incident_id = format!("sha256:{}", "d".repeat(64));
        insert_purging_incident(store, &incident_id);
        create_managed_copy_file(store, "generations/t56-generation/source/nested/file.txt");
        let inventory = register_deleted_managed_tree(store, &incident_id);
        let changed = store
            .project_dir()
            .join("generations/t56-generation/source/nested");
        std::fs::remove_dir(&changed).unwrap();
        let target = tempfile::tempdir().unwrap();
        let sentinel = target.path().join("unmodified.txt");
        std::fs::write(&sentinel, b"outside managed tree").unwrap();
        std::os::unix::fs::symlink(target.path(), &changed).unwrap();

        assert!(!delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(
            std::fs::symlink_metadata(&changed)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside managed tree");

        std::fs::remove_file(&changed).unwrap();
        std::fs::create_dir(&changed).unwrap();
        assert!(delete_managed_copy_directories(store, &incident_id, &inventory).unwrap());
        assert!(!store.project_dir().join("generations").exists());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside managed tree");
        let unresolved: bool = store
            .read_connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_sensitive_residuals
                 WHERE incident_id=?1 AND resolved_ms IS NULL)",
                [&incident_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(unresolved, "the symlink incident remains incomplete");
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty()
            && haystack
                .windows(needle.len())
                .any(|window| window == needle)
    }

    fn contains_bytes_in_tree(root: &Path, needle: &[u8]) -> std::io::Result<bool> {
        let metadata = std::fs::symlink_metadata(root)?;
        if metadata.file_type().is_symlink() {
            return Ok(false);
        }
        if metadata.is_file() {
            return Ok(contains_bytes(&std::fs::read(root)?, needle));
        }
        if metadata.is_dir() {
            for entry in std::fs::read_dir(root)? {
                if contains_bytes_in_tree(&entry?.path(), needle)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn view_snapshot(store: &CollaborationStore, view: &str) -> Vec<FileItem> {
        let mut items = Vec::new();
        let mut unknown = Vec::new();
        collect_view_tree(
            store,
            Path::new(&format!("views/{view}")),
            &mut items,
            &mut unknown,
        )
        .unwrap();
        assert!(unknown.is_empty());
        items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        items
    }

    #[cfg(unix)]
    fn view_snapshot_except_path(
        store: &CollaborationStore,
        view: &str,
        excluded_relative: &str,
    ) -> Vec<FileItem> {
        let mut items = Vec::new();
        let mut unknown = Vec::new();
        collect_view_tree(
            store,
            Path::new(&format!("views/{view}")),
            &mut items,
            &mut unknown,
        )
        .unwrap();
        items.retain(|item| item.relative_path.trim_end_matches('/') != excluded_relative);
        unknown.retain(|path| path.trim_end_matches('/') != excluded_relative);
        assert!(unknown.is_empty());
        items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        items
    }

    #[cfg(unix)]
    fn view_layout_refusal_case(case: &str) {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let capture_receipt =
            match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
                capture::CaptureOutcome::Acknowledged(receipt) => receipt,
                _ => panic!("capture did not acknowledge"),
            };
        let repo_name = format!("t56-pin-{case}");
        let profile = crate::analysis_view::ViewProfile::current(&repo_name);
        let options = crate::analysis_view::ViewOptions::new(profile);
        let view =
            crate::analysis_view::build_view(&fixture.v.f.store, &capture_receipt.result, &options)
                .unwrap();
        crate::analysis_view::hold_view(&fixture.v.f.store, &view, "t56-pin-control-holder", None)
            .unwrap();

        complete_fixture_wave(&mut fixture);
        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 synthetic pin-layout control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(format!("t56-pin-control-{case}").as_bytes()).hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();

        let held =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!held.completed);
        assert!(!held.status.managed_cleanup_complete);
        assert!(store.project_dir().join("views").join(&view).exists());
        assert!(held.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_reader_or_hold_active"
                && residual.path == format!("views/{view}/")
        }));

        assert!(
            crate::analysis_view::release_view_hold(store, &view, "t56-pin-control-holder")
                .unwrap()
        );
        let current = strict_current_generation(
            &store
                .project_dir()
                .join("views")
                .join(&view)
                .join("CURRENT"),
        )
        .unwrap();
        let pin_relative = format!("views/{view}/gen-{current}/.pin");
        let current_relative = format!("views/{view}/CURRENT");
        let is_pin_case = matches!(case, "missing-pin" | "directory-pin" | "symlink-pin");
        let excluded_relative = if is_pin_case {
            pin_relative.as_str()
        } else {
            current_relative.as_str()
        };
        let before = view_snapshot_except_path(store, &view, excluded_relative);
        let fault_path = store.project_dir().join(excluded_relative);
        match case {
            "missing-pin" => std::fs::remove_file(&fault_path).unwrap(),
            "directory-pin" => {
                std::fs::remove_file(&fault_path).unwrap();
                std::fs::create_dir(&fault_path).unwrap();
            }
            "symlink-pin" => {
                std::fs::remove_file(&fault_path).unwrap();
                std::os::unix::fs::symlink("/dev/null", &fault_path).unwrap();
            }
            "missing-current" => std::fs::remove_file(&fault_path).unwrap(),
            "symlink-current" => {
                std::fs::remove_file(&fault_path).unwrap();
                std::os::unix::fs::symlink("/dev/null", &fault_path).unwrap();
            }
            "malformed-current" => std::fs::write(&fault_path, b"not-a-generation\n").unwrap(),
            _ => panic!("unknown view-layout control"),
        }
        let after_mutation = view_snapshot_except_path(store, &view, excluded_relative);
        assert_eq!(before, after_mutation);

        let refused =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!refused.completed);
        assert!(!refused.status.managed_cleanup_complete);
        assert!(refused.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_layout_unclassified"
                && residual.path == format!("views/{view}/")
                && residual.resolved_ms.is_none()
        }));
        let view_item_states = refused
            .status
            .items
            .iter()
            .filter(|item| item.path.starts_with(&format!("views/{view}/")))
            .map(|item| format!("{}={}", item.path, item.state))
            .collect::<Vec<_>>();
        assert!(
            refused.status.items.iter().all(|item| {
                !item.path.starts_with(&format!("views/{view}/"))
                    || item.state != "deleted"
                    || item.path
                        == format!(
                            "views/{view}/holds/{}",
                            hold_filename("t56-pin-control-holder")
                        )
            }),
            "view item states after refusal: {view_item_states:?}; residuals: {:?}",
            refused.status.residuals
        );
        assert_eq!(
            view_snapshot_except_path(store, &view, excluded_relative),
            after_mutation
        );

        let retry =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!retry.completed);
        assert!(!retry.status.managed_cleanup_complete);
        assert_eq!(
            view_snapshot_except_path(store, &view, excluded_relative),
            after_mutation
        );
        match case {
            "missing-pin" | "missing-current" => assert!(!fault_path.exists()),
            "directory-pin" => assert!(fault_path.is_dir()),
            "symlink-pin" => assert!(
                std::fs::symlink_metadata(&fault_path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            ),
            "symlink-current" => assert!(
                std::fs::symlink_metadata(&fault_path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            ),
            "malformed-current" => {
                assert_eq!(std::fs::read(&fault_path).unwrap(), b"not-a-generation\n")
            }
            _ => unreachable!(),
        }
    }

    #[cfg(unix)]
    fn preinventory_view_layout_refusal_case(case: &str) {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let receipt = match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
            capture::CaptureOutcome::Acknowledged(receipt) => receipt,
            _ => panic!("capture did not acknowledge"),
        };
        let options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("t56-preinventory-view-fixture"),
        );
        let view = crate::analysis_view::build_view(&fixture.v.f.store, &receipt.result, &options)
            .unwrap();
        let view_root = fixture.v.f.store.project_dir().join("views").join(&view);
        let fault_relative = match case {
            "preinventory-symlink-pin" => {
                let current = strict_current_generation(&view_root.join("CURRENT")).unwrap();
                format!("views/{view}/gen-{current}/.pin")
            }
            "preinventory-symlink-current"
            | "preinventory-malformed-current"
            | "preinventory-oversized-current" => format!("views/{view}/CURRENT"),
            _ => panic!("unknown pre-inventory view-layout control"),
        };
        let fault_path = fixture.v.f.store.project_dir().join(&fault_relative);
        match case {
            "preinventory-symlink-pin" | "preinventory-symlink-current" => {
                std::fs::remove_file(&fault_path).unwrap();
                std::os::unix::fs::symlink("/dev/null", &fault_path).unwrap();
            }
            "preinventory-malformed-current" => {
                std::fs::write(&fault_path, b"not-a-generation\n").unwrap();
            }
            "preinventory-oversized-current" => {
                std::fs::write(&fault_path, vec![b'x'; 26]).unwrap();
            }
            _ => unreachable!(),
        }

        complete_fixture_wave(&mut fixture);
        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 pre-inventory view-layout control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(format!("t56-preinventory-{case}").as_bytes()).hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();
        let refused =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!refused.completed);
        assert!(!refused.status.managed_cleanup_complete);
        assert!(view_root.exists());
        assert!(refused.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_layout_unclassified"
                && (residual.path == format!("views/{view}/") || residual.path == "views/")
                && residual.resolved_ms.is_none()
        }));
        match case {
            "preinventory-symlink-pin" | "preinventory-symlink-current" => {
                assert!(
                    std::fs::symlink_metadata(&fault_path)
                        .unwrap()
                        .file_type()
                        .is_symlink()
                )
            }
            "preinventory-malformed-current" => {
                assert_eq!(std::fs::read(&fault_path).unwrap(), b"not-a-generation\n")
            }
            "preinventory-oversized-current" => {
                assert_eq!(std::fs::read(&fault_path).unwrap(), vec![b'x'; 26])
            }
            _ => unreachable!(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn preinventory_symlinked_view_pin_is_recorded_as_a_root_residual() {
        preinventory_view_layout_refusal_case("preinventory-symlink-pin");
    }

    #[cfg(unix)]
    #[test]
    fn preinventory_symlinked_current_is_recorded_as_a_root_residual() {
        preinventory_view_layout_refusal_case("preinventory-symlink-current");
    }

    #[cfg(unix)]
    #[test]
    fn preinventory_malformed_current_is_recorded_as_a_root_residual() {
        preinventory_view_layout_refusal_case("preinventory-malformed-current");
    }

    #[cfg(unix)]
    #[test]
    fn preinventory_oversized_current_is_recorded_as_a_root_residual() {
        preinventory_view_layout_refusal_case("preinventory-oversized-current");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_view_inventory_discards_partial_items_and_persists_root_residual() {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;
        use std::os::unix::fs::PermissionsExt;

        struct RestorePermissions {
            path: PathBuf,
            mode: u32,
        }

        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(
                    &self.path,
                    std::fs::Permissions::from_mode(self.mode),
                );
            }
        }

        let mut fixture = crate::local_generation::tests::Fixture::new();
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let receipt = match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
            capture::CaptureOutcome::Acknowledged(receipt) => receipt,
            _ => panic!("capture did not acknowledge"),
        };
        let options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("t56-unreadable-view-fixture"),
        );
        let view = crate::analysis_view::build_view(&fixture.v.f.store, &receipt.result, &options)
            .unwrap();
        let view_root = fixture.v.f.store.project_dir().join("views").join(&view);
        complete_fixture_wave(&mut fixture);
        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 unreadable view inventory control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(b"t56-unreadable-view-control").hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();

        let mode = std::fs::metadata(&view_root).unwrap().permissions().mode();
        let restore_permissions = RestorePermissions {
            path: view_root.clone(),
            mode,
        };
        std::fs::set_permissions(&view_root, std::fs::Permissions::from_mode(0o0)).unwrap();
        assert!(std::fs::read_dir(&view_root).is_err());
        let result =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest);
        drop(restore_permissions);

        let refused = result.unwrap();
        assert!(!refused.completed);
        assert!(!refused.status.managed_cleanup_complete);
        assert!(view_root.exists());
        assert!(
            refused
                .status
                .items
                .iter()
                .all(|item| !item.path.starts_with("views/"))
        );
        assert!(refused.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_layout_unclassified"
                && residual.path == "views/"
                && residual.resolved_ms.is_none()
        }));
    }

    #[cfg(unix)]
    #[test]
    fn missing_view_pin_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("missing-pin");
    }

    #[cfg(unix)]
    #[test]
    fn non_regular_view_pin_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("directory-pin");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_view_pin_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("symlink-pin");
    }

    #[cfg(unix)]
    #[test]
    fn missing_current_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("missing-current");
    }

    #[cfg(unix)]
    #[test]
    fn malformed_current_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("malformed-current");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_current_with_content_is_a_refusal_only_residual() {
        view_layout_refusal_case("symlink-current");
    }

    #[cfg(unix)]
    #[test]
    fn oversized_current_control_file_is_rejected_before_parsing() {
        let root = tempfile::tempdir().unwrap();
        let current = root.path().join("CURRENT");
        std::fs::write(&current, vec![b'x'; 26]).unwrap();
        assert!(strict_current_generation(&current).is_err());
    }

    fn view_hold_control_case(case: &str) {
        use crate::collaboration_archive::ObjectDigest;
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let receipt = match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
            capture::CaptureOutcome::Acknowledged(receipt) => receipt,
            _ => panic!("capture did not acknowledge"),
        };
        let options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("t56-hold-fixture"),
        );
        let view = crate::analysis_view::build_view(&fixture.v.f.store, &receipt.result, &options)
            .unwrap();
        let holder = format!("t56-{case}-holder");
        let expiry = (case == "expired-hold").then_some(0);
        crate::analysis_view::hold_view(&fixture.v.f.store, &view, &holder, expiry).unwrap();
        let view_root = fixture.v.f.store.project_dir().join("views").join(&view);
        let hold_path = view_root.join("holds").join(hold_filename(&holder));
        if case == "malformed-hold" {
            std::fs::write(&hold_path, b"{").unwrap();
        }

        complete_fixture_wave(&mut fixture);
        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 synthetic hold control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            ObjectDigest::of(format!("t56-hold-control-{case}").as_bytes()).hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();
        let blocked =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!blocked.completed);
        assert!(view_root.exists());
        let expected_code = if case == "expired-hold" {
            "analysis_view_reader_or_hold_active"
        } else {
            "analysis_view_layout_unclassified"
        };
        assert!(blocked.status.residuals.iter().any(|residual| {
            residual.code == expected_code
                && residual.path == format!("views/{view}/")
                && residual.resolved_ms.is_none()
        }));

        if case == "expired-hold" {
            assert!(crate::analysis_view::release_view_hold(store, &view, &holder).unwrap());
            let retry =
                purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                    .unwrap();
            assert!(!retry.completed);
            assert!(!view_root.exists());
            assert!(retry.status.residuals.iter().any(|residual| {
                residual.code == expected_code && residual.resolved_ms.is_some()
            }));
        } else {
            let recorded = std::fs::read(&hold_path).unwrap();
            let retry =
                purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                    .unwrap();
            assert!(!retry.completed);
            assert!(view_root.exists());
            assert_eq!(std::fs::read(&hold_path).unwrap(), recorded);
            assert!(retry.status.residuals.iter().any(|residual| {
                residual.code == expected_code && residual.resolved_ms.is_none()
            }));
        }
    }

    #[cfg(unix)]
    #[test]
    fn expired_view_hold_remains_a_blocker_until_explicit_release() {
        view_hold_control_case("expired-hold");
    }

    #[cfg(unix)]
    #[test]
    fn malformed_view_hold_is_a_refusal_only_residual() {
        view_hold_control_case("malformed-hold");
    }

    #[cfg(unix)]
    #[test]
    fn terminal_view_state_after_last_pin_unlink_finishes_directory_cleanup() {
        use crate::collaboration_capture as capture;

        let mut fixture = crate::local_generation::tests::Fixture::new();
        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let receipt = match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
            capture::CaptureOutcome::Acknowledged(receipt) => receipt,
            _ => panic!("capture did not acknowledge"),
        };
        let options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("t56-terminal-view-fixture"),
        );
        let view = crate::analysis_view::build_view(&fixture.v.f.store, &receipt.result, &options)
            .unwrap();
        complete_fixture_wave(&mut fixture);
        let store = &mut fixture.v.f.store;
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 terminal view partition control",
        )
        .unwrap();
        let incident_id = format!(
            "sha256:{}",
            crate::collaboration_archive::ObjectDigest::of(b"t56-terminal-view-control").hex()
        );
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();
        let marker = marker_for_incident(store, &incident_id, &quarantined.request_digest).unwrap();

        let Some(_archive) = crate::collaboration_gc::try_admin_exclusive(store).unwrap() else {
            panic!("archive barrier was unexpectedly busy");
        };
        let Some(_response) = try_response_exclusive(store).unwrap() else {
            panic!("response barrier was unexpectedly busy");
        };
        let witness = crate::local_authority::status(store).unwrap();
        let _frozen = crate::local_authority::frozen_guard(store, &witness.epoch).unwrap();
        let inventory = prepare_inventory(store, &marker).unwrap();
        let (groups, malformed) = view_groups(&inventory);
        assert!(malformed.is_empty());
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.relative_root, format!("views/{view}/"));
        let current = group
            .items
            .iter()
            .find(|item| item.relative_path == format!("views/{view}/CURRENT"))
            .unwrap();
        let mut pins = Vec::new();
        for item in group
            .items
            .iter()
            .filter(|item| item.relative_path.ends_with("/.pin"))
        {
            let path = store.project_dir().join(&item.relative_path);
            let file = open_and_lock_view_pin(&path, item).unwrap();
            pins.push(LockedViewPin {
                item: item.clone(),
                _file: file,
            });
        }
        assert_eq!(pins.len(), 1);

        for item in &group.items {
            if !is_directory_item(&item.relative_path)
                && item
                    .relative_path
                    .starts_with(&format!("{}gen-", group.relative_root))
                && !item.relative_path.ends_with("/.pin")
            {
                delete_view_file(store, &incident_id, item).unwrap();
            }
        }
        for item in &group.items {
            if is_directory_item(&item.relative_path)
                || item.relative_path == current.relative_path
                || item.relative_path.ends_with("/.pin")
                || item
                    .relative_path
                    .starts_with(&format!("{}gen-", group.relative_root))
            {
                continue;
            }
            delete_view_file(store, &incident_id, item).unwrap();
        }
        delete_view_file(store, &incident_id, current).unwrap();
        for pin in &pins {
            delete_view_file(store, &incident_id, &pin.item).unwrap();
        }
        drop(pins);
        drop(_frozen);
        drop(_response);
        drop(_archive);

        let resumed =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!resumed.completed);
        let pending_items = resumed
            .status
            .items
            .iter()
            .filter(|item| item.state != "deleted")
            .map(|item| format!("{}={}", item.path, item.state))
            .collect::<Vec<_>>();
        let unclassified_residuals = resumed
            .status
            .residuals
            .iter()
            .filter(|residual| residual.permanence == "unclassified")
            .map(|residual| format!("{}:{}", residual.code, residual.path))
            .collect::<Vec<_>>();
        let uncleared_tables = resumed
            .status
            .database_tables
            .iter()
            .filter(|table| table.state != "cleared")
            .map(|table| format!("{}={}", table.table, table.state))
            .collect::<Vec<_>>();
        assert!(
            resumed.status.managed_cleanup_complete,
            "managed cleanup incomplete: pending_items={pending_items:?}, unclassified={unclassified_residuals:?}, uncleared_tables={uncleared_tables:?}, cleanup_receipt={:?}",
            resumed.status.database_cleanup_completed_ms
        );
        assert!(!store.project_dir().join("views").join(&view).exists());
        assert!(!store.project_dir().join("views").exists());
        assert!(
            resumed
                .status
                .items
                .iter()
                .filter(|item| { item.path.starts_with(&format!("views/{view}/")) })
                .all(|item| item.state == "deleted")
        );
    }

    #[test]
    fn a_durable_marker_blocks_resume_and_quarantine_retry_repairs_missing_row() {
        let fixture = crate::local_target::tests::Fixture::new();
        let mut store = fixture.store;
        let owner =
            crate::local_target::acquire_controller(&mut store, "target", "appointed").unwrap();
        let frozen = crate::local_authority::freeze(
            &mut store,
            owner.authority_epoch(),
            "sensitive response",
        )
        .unwrap();
        let incident_id = format!("sha256:{}", "c".repeat(64));
        let issuer_label = "local-operator";
        let reason_code = ReasonCode::SuspectedTestSecretExposure;
        let uid = operator_uid().unwrap();
        let digest = request_digest(
            store.project().as_str(),
            &incident_id,
            issuer_label,
            uid,
            frozen.epoch.as_str(),
            reason_code,
        );
        create_marker(
            &store,
            &Marker {
                version: 1,
                project_key: store.project().as_str().into(),
                incident_id: incident_id.clone(),
                issuer_label: issuer_label.into(),
                operator_uid: uid,
                authority_epoch: frozen.epoch.as_str().into(),
                scope_kind: SCOPE_KIND.into(),
                scope_id: store.project().as_str().into(),
                reason_code,
                request_digest: digest.clone(),
                created_ms: now_ms(),
            },
        )
        .unwrap();

        assert!(matches!(
            crate::local_authority::resume(&mut store, &frozen.epoch),
            Err(crate::local_authority::AuthorityError::Frozen)
        ));
        let status = quarantine(
            &mut store,
            &incident_id,
            issuer_label,
            frozen.epoch.as_str(),
            reason_code,
        )
        .unwrap();
        assert_eq!(status.request_digest, digest);
        assert_eq!(status.state, "quarantined");
    }

    #[cfg(unix)]
    #[test]
    fn synthetic_source_token_is_blocked_and_managed_copies_are_removed_with_residuals() {
        use crate::collaboration_archive::{self as archive, ObjectDigest};
        use crate::collaboration_capture as capture;
        use crate::collaboration_context as context;

        let playground_parent = std::path::Path::new("/private/tmp");
        let run_root = if playground_parent.is_dir() {
            tempfile::Builder::new()
                .prefix("aethyme-t56-playground-")
                .tempdir_in(playground_parent)
                .unwrap()
        } else {
            tempfile::Builder::new()
                .prefix("aethyme-t56-playground-")
                .tempdir()
                .unwrap()
        };
        let nonce = capture::OperationId::mint().unwrap();
        let token = format!("secret_{}", nonce.as_str().trim_start_matches("cap-"));
        let token_bytes = token.as_bytes();
        let mut fixture = crate::local_generation::tests::Fixture::with_source_marker_in(
            token_bytes,
            run_root.path(),
        );
        let prepared = fixture.prepare("t56-generation").unwrap();
        // Keep the fixture's own wave terminal so the synthetic unknown job
        // below is the only unresolved-work witness exercised by purge.
        complete_fixture_wave(&mut fixture);
        let generation_root = prepared.absolute_root().to_path_buf();
        assert!(
            contains_bytes(
                &std::fs::read(generation_root.join("src/credential.rs")).unwrap(),
                token_bytes
            ),
            "prepared generation omitted the synthetic source marker"
        );

        let source_repository = fixture.v.f._repo.path().to_path_buf();
        let capture_request = capture::CaptureRequest {
            operation_id: capture::OperationId::mint().unwrap(),
            repository: source_repository.clone(),
            base: fixture.v.f.a.base.commit.clone(),
            result: fixture.v.f.a.result.commit.clone(),
            policy: capture::CapturePolicy::Required,
            retention: capture::RetentionBoundary::UntilReleased,
        };
        let capture_receipt =
            match capture::capture(&mut fixture.v.f.store, &capture_request).unwrap() {
                capture::CaptureOutcome::Acknowledged(receipt) => receipt,
                _ => panic!("capture did not acknowledge"),
            };
        let snapshot =
            archive::snapshot_of_commit(&source_repository, &fixture.v.f.a.result.commit).unwrap();
        let credential = snapshot
            .entries()
            .iter()
            .find(|entry| entry.path() == b"src/credential.rs")
            .expect("source snapshot contains the synthetic source file");
        let content_digest = ObjectDigest::from_bytes(*credential.content_sha256());
        assert!(contains_bytes(
            &archive::read_object(&fixture.v.f.store, &content_digest).unwrap(),
            token_bytes
        ));

        let brief_bytes = format!(r#"{{"intent":"retain {token}"}}"#);
        let brief = aethyme_contracts::experimental_v0::brief::Brief::from_decision_file(
            brief_bytes.as_bytes(),
        )
        .unwrap();
        context::attach_brief(
            &mut fixture.v.f.store,
            &capture_receipt.contribution,
            &brief,
        )
        .unwrap();
        let query = context::ContextQuery {
            // The captured contribution changes one.txt; credential.rs is
            // present in both source snapshots and therefore is not a match.
            scope: vec![b"one.txt".to_vec()],
            source: Some(capture_receipt.result.clone()),
            analysis: Vec::new(),
            budget: Default::default(),
        };
        let cached =
            context::retrieve_cached(&mut fixture.v.f.store, &query, &context::LocalProject)
                .unwrap();
        assert!(contains_bytes(&cached.record, token_bytes));

        let view_options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("t56-fixture"),
        );
        let view = crate::analysis_view::build_view(
            &fixture.v.f.store,
            &capture_receipt.result,
            &view_options,
        )
        .unwrap();
        let superseded_reader = crate::analysis_view::open_view(&fixture.v.f.store, &view).unwrap();
        assert_eq!(superseded_reader.manifest().generation, 1);
        let rebuilt = crate::analysis_view::build_view(
            &fixture.v.f.store,
            &capture_receipt.result,
            &view_options,
        )
        .unwrap();
        assert_eq!(rebuilt, view);
        let reader = crate::analysis_view::open_view(&fixture.v.f.store, &view).unwrap();
        assert_eq!(reader.manifest().generation, 2);
        let references = reader.find_references(&token, 16).unwrap();
        let reference_record = references.to_record().0;
        assert!(contains_bytes(&reference_record, b"src/credential.rs"));
        assert!(!contains_bytes(&reference_record, token_bytes));
        let view_root = fixture.v.f.store.project_dir().join("views").join(&view);
        let generation = strict_current_generation(&view_root.join("CURRENT")).unwrap();
        assert!(
            contains_bytes_in_tree(
                &view_root.join(format!("gen-{generation}/facts/.aethyme/graph")),
                token_bytes
            )
            .unwrap()
        );
        crate::analysis_view::hold_view(&fixture.v.f.store, &view, "t56-synthetic-holder", None)
            .unwrap();

        let scope = crate::local_restore::Scope {
            origin: fixture.v.f.store.project().as_str().to_string(),
            visibility: "local_project".into(),
            audience: "t56-fixture-receiver".into(),
        };
        let selection = crate::local_restore::Selection {
            sources: vec![capture_receipt.result.clone()],
            records: Vec::new(),
        };
        let export_path = run_root.path().join("external-export.bundle");
        crate::local_restore::export_to_path(
            &mut fixture.v.f.store,
            &fixture.v.owner,
            &scope,
            &selection,
            &export_path,
        )
        .unwrap();
        let exported = std::fs::read(&export_path).unwrap();
        assert!(contains_bytes(&exported, token_bytes));
        let verified = crate::local_restore::verify(
            &exported,
            &crate::local_restore::ReceiverPolicy {
                bundle: ObjectDigest::of(&exported),
                scope: scope.clone(),
            },
        )
        .unwrap();
        let binding =
            crate::local_restore::bind_receiver(&fixture.v.f.store, &fixture.v.owner, &verified)
                .unwrap();
        let imported = crate::local_restore::import(
            &mut fixture.v.f.store,
            &fixture.v.owner,
            &binding,
            &verified,
        )
        .unwrap();
        crate::local_restore::show(&fixture.v.f.store, &imported.id).unwrap();
        let rehearsed_root = crate::local_restore::rehearse(
            &mut fixture.v.f.store,
            &fixture.v.owner,
            &imported.id,
            &capture_receipt.result,
            "t56-rehearsal",
        )
        .unwrap();
        assert!(contains_bytes(
            &std::fs::read(rehearsed_root.join("src/credential.rs")).unwrap(),
            token_bytes
        ));

        let source_worktree_copy = source_repository.join("sensitive-test-material.txt");
        std::fs::write(&source_worktree_copy, token_bytes).unwrap();
        let project_dir = fixture.v.f.store.project_dir().to_path_buf();
        let (host_root, fixture_repository, remote_root) = fixture.root_paths();
        assert_eq!(source_repository, fixture_repository);
        let store = &mut fixture.v.f.store;
        let wave: String = store
            .read_connection()
            .query_row(
                "SELECT wave FROM local_waves WHERE target=?1 LIMIT 1",
                [fixture.v.owner.target()],
                |row| row.get(0),
            )
            .unwrap();
        let synthetic_job = "t56-synthetic-unknown-job";
        store
            .connection()
            .execute(
                "INSERT INTO local_controller_runs(wave,id,epoch,state,body,observation)
                 VALUES(?1,?2,?3,'unknown',?4,?5)",
                rusqlite::params![
                    wave,
                    synthetic_job,
                    fixture.v.owner.authority_epoch().as_str(),
                    b"synthetic unknown-work witness".as_slice(),
                    b"test-only; no native dispatch".as_slice(),
                ],
            )
            .unwrap();

        let incident_id = format!("sha256:{}", ObjectDigest::of(token_bytes).hex());
        let frozen = crate::local_authority::freeze(
            store,
            fixture.v.owner.authority_epoch(),
            "T56 synthetic fixture",
        )
        .unwrap();
        let quarantined = quarantine(
            store,
            &incident_id,
            "local-test-operator",
            frozen.epoch.as_str(),
            ReasonCode::SuspectedTestSecretExposure,
        )
        .unwrap();
        assert!(matches!(
            ensure_available(store),
            Err(SensitiveError::Quarantined)
        ));
        assert!(archive::read_object(store, &content_digest).is_err());
        assert!(archive::has_object(store, &content_digest).is_err());
        assert!(capture::receipt(store, &capture_request.operation_id).is_err());
        assert!(capture::recover(store).is_err());
        assert!(capture::abort(store, &capture_request.operation_id).is_err());
        assert!(capture::capture(store, &capture_request).is_err());
        assert!(context::retrieve_cached(store, &query, &context::LocalProject).is_err());
        assert!(
            crate::analysis_view::build_view(store, &capture_receipt.result, &view_options)
                .is_err()
        );
        assert!(crate::analysis_view::open_view(store, &view).is_err());
        assert!(reader.find_references(&token, 16).is_err());
        assert!(superseded_reader.find_references(&token, 16).is_err());
        assert!(crate::local_generation::load_prepared(store, prepared.id()).is_err());
        assert!(crate::local_restore::show(store, &imported.id).is_err());
        assert!(crate::local_restore::bind_receiver(store, &fixture.v.owner, &verified).is_err());
        assert!(
            crate::local_restore::import(store, &fixture.v.owner, &binding, &verified).is_err()
        );
        assert!(
            crate::local_restore::rehearse(
                store,
                &fixture.v.owner,
                &imported.id,
                &capture_receipt.result,
                "t56-after-quarantine"
            )
            .is_err()
        );
        assert!(
            crate::local_restore::export_to_path(
                store,
                &fixture.v.owner,
                &scope,
                &selection,
                &run_root.path().join("blocked-export.bundle")
            )
            .is_err()
        );
        assert_eq!(quarantined.state, "quarantined");

        assert!(matches!(
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest),
            Err(SensitiveError::UnknownWork)
        ));
        store
            .connection()
            .execute(
                "UPDATE local_controller_runs SET state='completed' WHERE id=?1",
                [synthetic_job],
            )
            .unwrap();
        let first_purge =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!first_purge.completed);
        assert!(
            !generation_root.exists(),
            "retained generated source root {}; generation inventory states: {:?}; unclassified residuals: {:?}",
            generation_root
                .strip_prefix(&project_dir)
                .unwrap_or(&generation_root)
                .display(),
            first_purge
                .status
                .items
                .iter()
                .filter(|item| item.path.starts_with("generations/"))
                .map(|item| format!("{}={}", item.path, item.state))
                .collect::<Vec<_>>(),
            first_purge
                .status
                .residuals
                .iter()
                .filter(|residual| residual.permanence == "unclassified")
                .map(|residual| format!("{}:{}", residual.code, residual.path))
                .collect::<Vec<_>>()
        );
        assert!(!rehearsed_root.exists());
        assert!(host_root.exists());
        assert!(project_dir.join("views").join(&view).exists());
        let held_view = view_snapshot(store, &view);
        assert!(first_purge.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_reader_or_hold_active"
                && residual.path == format!("views/{view}/")
                && residual.resolved_ms.is_none()
        }));
        assert!(source_worktree_copy.is_file());
        assert!(contains_bytes(
            &std::fs::read(&source_worktree_copy).unwrap(),
            token_bytes
        ));
        assert!(contains_bytes(
            &std::fs::read(&export_path).unwrap(),
            token_bytes
        ));
        assert!(remote_root.exists());
        let remote_source = archive::git(&remote_root)
            .args(["show", "refs/heads/accepted:src/credential.rs"])
            .output()
            .unwrap();
        assert!(
            remote_source.status.success(),
            "provider mirror source is present"
        );
        assert!(contains_bytes(&remote_source.stdout, token_bytes));
        assert!(first_purge.status.residuals.iter().any(|residual| {
            residual.code == "captured_source_repository_copy"
                && residual.path == source_repository.to_string_lossy()
        }));
        assert!(first_purge.status.residuals.iter().any(|residual| {
            residual.code == "git_worktrees_and_remotes" && residual.path.is_empty()
        }));
        assert!(first_purge.status.residuals.iter().any(|residual| {
            residual.code == "previous_external_export_copy"
                && residual.path == export_path.to_string_lossy()
        }));
        assert!(!first_purge.status.managed_cleanup_complete);

        assert!(
            crate::analysis_view::release_view_hold(store, &view, "t56-synthetic-holder").unwrap()
        );
        let released_hold_view = view_snapshot(store, &view);
        assert_ne!(held_view, released_hold_view);
        let pin_busy_purge =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!pin_busy_purge.completed);
        assert_eq!(view_snapshot(store, &view), released_hold_view);
        assert!(pin_busy_purge.status.residuals.iter().any(|residual| {
            residual.code == "analysis_view_reader_or_hold_active"
                && residual.path == format!("views/{view}/")
                && residual.resolved_ms.is_none()
        }));
        drop(reader);
        let superseded_pin_purge =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!superseded_pin_purge.completed);
        assert_eq!(view_snapshot(store, &view), released_hold_view);
        assert!(
            superseded_pin_purge
                .status
                .residuals
                .iter()
                .any(|residual| {
                    residual.code == "analysis_view_reader_or_hold_active"
                        && residual.path == format!("views/{view}/")
                        && residual.resolved_ms.is_none()
                })
        );
        drop(superseded_reader);
        let final_purge =
            purge_after_transient_contention(store, &incident_id, &quarantined.request_digest)
                .unwrap();
        assert!(!final_purge.completed);
        let final_pending_items = final_purge
            .status
            .items
            .iter()
            .filter(|item| item.state != "deleted")
            .map(|item| format!("{}={}", item.path, item.state))
            .collect::<Vec<_>>();
        let final_unclassified = final_purge
            .status
            .residuals
            .iter()
            .filter(|residual| residual.permanence == "unclassified")
            .map(|residual| format!("{}:{}", residual.code, residual.path))
            .collect::<Vec<_>>();
        assert!(
            final_purge.status.managed_cleanup_complete,
            "final managed cleanup incomplete: inventory={:?}, pending_items={final_pending_items:?}, unclassified={final_unclassified:?}, cleanup_receipt={:?}",
            final_purge.status.managed_inventory_digest,
            final_purge.status.database_cleanup_completed_ms
        );
        assert!(!project_dir.join("views").join(&view).exists());
        assert!(!project_dir.join("views").exists());
        assert!(contains_bytes(
            &std::fs::read(&export_path).unwrap(),
            token_bytes
        ));
        assert_eq!(final_purge.status.state, "quarantined");
    }
}

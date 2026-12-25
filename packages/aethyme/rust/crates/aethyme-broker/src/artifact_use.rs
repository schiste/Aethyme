//! Per-checkout admission for work that may read or write managed artifacts.
//!
//! A producer holds a shared advisory lock and a durable marker for the
//! lifetime of its managed work. A future collector may proceed only after a
//! nonblocking exclusive try succeeds and the bounded marker inventory is
//! complete and empty. The marker is deliberately not removed by `Drop`: a
//! crashed producer may have left descendants running after its lock descriptor
//! was closed. Old clients that do not use this protocol remain unknown; this
//! module does not grant deletion authority.
//! Synchronous preparation also holds a shared scope lock; each child it
//! dispatches acquires its own durable producer marker before dispatch.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "artifact_use/admission.rs"]
mod admission;
#[path = "artifact_use/admission_wait.rs"]
mod admission_wait;
#[path = "artifact_use/disposition.rs"]
mod disposition;
#[path = "artifact_use/existing_locations.rs"]
mod existing_locations;
#[path = "artifact_use/file_identity.rs"]
mod file_identity;
#[path = "artifact_use_inventory.rs"]
pub(crate) mod inventory;
#[path = "artifact_use/keys.rs"]
mod keys;
#[path = "artifact_use/layout_recovery.rs"]
mod layout_recovery;
#[path = "artifact_use/locations.rs"]
mod locations;
#[path = "artifact_use/marker_creation.rs"]
mod marker_creation;
#[path = "artifact_use/marker_directories.rs"]
mod marker_directories;
#[path = "artifact_use/marker_identity.rs"]
mod marker_identity;
#[path = "artifact_use/marker_paths.rs"]
mod marker_paths;
#[path = "artifact_use/new_marker_removal.rs"]
mod new_marker_removal;
#[path = "artifact_use/process_proof.rs"]
mod process_proof;
#[path = "artifact_use/process_start.rs"]
mod process_start;
#[path = "artifact_use/producer_exit.rs"]
mod producer_exit;
#[path = "artifact_use/producer_finish.rs"]
mod producer_finish;
#[path = "artifact_use/producer_marker_removal.rs"]
mod producer_marker_removal;
#[path = "artifact_use/producer_state.rs"]
mod producer_state;
#[path = "artifact_use/reclaim_marker_removal.rs"]
mod reclaim_marker_removal;
#[path = "artifact_use/reclaimer.rs"]
mod reclaimer;
#[path = "artifact_use/reconcile_apply_removal.rs"]
mod reconcile_apply_removal;
#[path = "artifact_use/reconcile_claim.rs"]
mod reconcile_claim;
#[path = "artifact_use/reconcile_entry.rs"]
mod reconcile_entry;
#[path = "artifact_use/reconcile_marker_removal.rs"]
mod reconcile_marker_removal;
#[path = "artifact_use/reconcile_reading.rs"]
mod reconcile_reading;
#[path = "artifact_use/volume_identity.rs"]
mod volume_identity;

pub(crate) use admission::begin_artifact_use;
pub(crate) use admission::begin_artifact_use_nonblocking;
pub(crate) use admission::begin_artifact_use_scope;
pub(crate) use admission::invocation_id;
use admission_wait::begin_artifact_use_with_layout_wait;
use disposition::reconciliation_disposition;
use existing_locations::open_existing_lock_readwrite;
use file_identity::directory_identity;
use file_identity::invalid_marker;
use file_identity::metadata_identity;
use keys::checkout_key;
use keys::next_nonce;
use keys::path_exists;
use keys::path_text;
use layout_recovery::layout_removed_underfoot;
use layout_recovery::lock_path_replaced;
#[cfg(test)]
use layout_recovery::run_after_layout_initialized_hook;
#[cfg(not(test))]
use layout_recovery::run_after_layout_initialized_hook;
use marker_creation::configure_nofollow;
use marker_creation::create_marker_file;
use marker_creation::open_existing_nofollow;
use marker_creation::write_new_marker;
use marker_identity::marker_identity_mismatch;
use marker_identity::marker_identity_mismatch_for;
use new_marker_removal::remove_new_marker;
use new_marker_removal::sync_directory;
#[cfg(unix)]
use process_proof::observe_process_identity;
use process_proof::process_and_group_proof_allows_removal;
pub(crate) use process_proof::process_and_group_proven_gone;
use process_proof::validate_reconciliation_process_identity;
use process_start::classify_process_start_observation;
use process_start::process_start_token;
use producer_exit::producer_proved_exited;
pub(crate) use reclaim_marker_removal::try_artifact_use_reclaimer_past_exited_producers;
pub(crate) use reclaim_marker_removal::try_artifact_use_reclaimer_past_leaked_producers;
use reclaimer::read_marker_file;
use reclaimer::read_marker_inventory;
pub(crate) use reclaimer::try_artifact_use_reclaimer;
use reconcile_apply_removal::apply_artifact_use_marker_reconciliation_impl;
use reconcile_claim::resolve_existing_locations;
pub(crate) use reconcile_entry::apply_artifact_use_marker_reconciliation;
pub(crate) use reconcile_entry::plan_artifact_use_marker_reconciliation;
use reconcile_marker_removal::attempt_reconcile_marker_removal;
use reconcile_reading::read_reconcile_marker_file_with_handle;
use reconcile_reading::read_reconcile_marker_inventory;
#[cfg(target_os = "macos")]
use volume_identity::capture_stable_volume_uuid;
#[cfg(not(target_os = "macos"))]
use volume_identity::capture_stable_volume_uuid;
pub(crate) use volume_identity::legacy_marker_review_hint;
use volume_identity::stable_volume_uuid_is_nonzero;

const LEGACY_MARKER_SCHEMA_VERSION: u32 = 1;

const STABLE_MARKER_SCHEMA_VERSION: u32 = 2;

/// Names the inventory rule that lists a schema-1 marker whose only
/// difference from this checkout is its mount-scoped device numbers.
pub(crate) const LEGACY_MARKER_DEVICE_RENUMBER_RULE: &str = "legacy_marker_device_renumber";

// B1's fail-closed reclaimer allowances below stay item-scoped. The same
// inventory bound also caps explicit marker reconciliation.
const MAX_MARKERS_PER_CHECKOUT: usize = 256;

const MAX_MARKER_BYTES: u64 = 16 * 1024;

const ARTIFACT_LAYOUT_LOCK_WAIT: Duration = Duration::from_secs(1);

const ARTIFACT_LAYOUT_LOCK_POLL: Duration = Duration::from_millis(10);

/// How many times admission re-initializes a layout that a reconciler removed
/// while it was opening it, before it asks the caller to retry.
const LAYOUT_REINITIALIZE_ATTEMPTS: u32 = 4;

static NEXT_MARKER_NONCE: AtomicU64 = AtomicU64::new(1);

// Test seam: makes the process start identity capture fail, as it does when
// the start token cannot be read.
#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_IDENTITY_CAPTURE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Immutable owned-process identity captured at the dispatch boundary. The
/// start token is opaque and comparable only on the host that created the
/// marker.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ProcessStartIdentity {
    pub(crate) pid: i32,
    pub(crate) process_group: i32,
    pub(crate) start_time: Option<u64>,
    pub(crate) start_time_clock: String,
}

/// Durable evidence for an unsettled or in-flight producer invocation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ArtifactUseMarker {
    pub(crate) schema_version: u32,
    pub(crate) nonce: String,
    pub(crate) primary_root: String,
    pub(crate) primary_device: u64,
    pub(crate) primary_inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) primary_volume_uuid: Option<[u8; 16]>,
    pub(crate) checkout_root: String,
    pub(crate) checkout_device: u64,
    pub(crate) checkout_inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checkout_volume_uuid: Option<[u8; 16]>,
    pub(crate) checkout_key: String,
    pub(crate) session_id: i64,
    pub(crate) invocation_id: String,
    pub(crate) phase: ArtifactUsePhase,
    pub(crate) process: Option<ProcessStartIdentity>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArtifactUsePhase {
    PreDispatch,
    Running,
}

/// Why a future artifact reclamation attempt could not prove the checkout idle.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ArtifactUseReclaimBlock {
    /// A producer or another exclusive user currently holds the inode lock.
    Contended,
    /// The advisory lock was available, but durable producer markers remain.
    /// `legacy_device_renumbered` counts schema-1 markers that matched this
    /// checkout on every field except mount-scoped device numbers (rule
    /// [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`]). They block exactly like any
    /// other unresolved marker; the count only explains why they are listed.
    UnknownProducer {
        markers: Vec<ArtifactUseMarker>,
        legacy_device_renumbered: usize,
    },
    /// This target does not support the protocol; automatic cleanup must stay off.
    ProtocolUnavailable,
}

/// Result of a bounded, nonblocking attempt to reserve a checkout for cleanup.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum ArtifactUseReclaimTry {
    Acquired(ArtifactUseReclaimer),
    Blocked(ArtifactUseReclaimBlock),
}

/// A caller may continue ordinary work without admission only when cleanup
/// remains disabled for every checkout on this unsupported target.
pub(crate) enum ArtifactUseAdmission {
    Admitted(Box<ArtifactUseProducer>),
    ProtocolUnavailable,
}

/// A shared checkout reservation for synchronous managed work that does not
/// dispatch a child. Child processes still need their own durable producer
/// markers, because this lock is released if the broker process exits.
pub(crate) enum ArtifactUseScopeAdmission {
    Admitted(ArtifactUseScope),
    ProtocolUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct DirectoryIdentity {
    device: u64,
    inode: u64,
}

/// One exact marker entry in an explicit, checkout-scoped reconciliation plan.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ArtifactUseReconcileMarker {
    pub(crate) filename: String,
    pub(crate) session_id: i64,
    pub(crate) invocation_id: String,
    pub(crate) bytes_sha256: String,
    pub(crate) file_device: u64,
    pub(crate) file_inode: u64,
    pub(crate) disposition: ArtifactUseReconcileDisposition,
}

/// A marker is removable only when both its PID identity and its recorded
/// process group were observed absent during the current plan/apply pass.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArtifactUseReconcileDisposition {
    RemoveIfConfirmed,
    Retain { reason: String },
    Unknown { reason: String },
}

/// Complete reviewed evidence for one closed session's canonical checkout
/// cohort. This grants marker-removal authority only.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ArtifactUseReconcilePlan {
    pub(crate) schema_version: u32,
    pub(crate) selected_session_id: i64,
    pub(crate) cohort: crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    pub(crate) primary_root: PathBuf,
    pub(crate) checkout_root: PathBuf,
    checkout_key: String,
    primary_identity: DirectoryIdentity,
    checkout_identity: DirectoryIdentity,
    marker_directory_identity: DirectoryIdentity,
    registry_witness: crate::worktree_registry::ArtifactUsePrimaryRootWitness,
    pub(crate) markers: Vec<ArtifactUseReconcileMarker>,
    pub(crate) digest: String,
}

/// Per-marker result from a digest-confirmed apply. An unconfirmed directory
/// sync means the unlink returned success but its crash durability is unknown.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ArtifactUseReconcileMarkerOutcome {
    pub(crate) filename: String,
    pub(crate) bytes_sha256: String,
    pub(crate) outcome: ArtifactUseReconcileOutcomeKind,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum ArtifactUseReconcileOutcomeKind {
    Removed {
        directory_sync: ArtifactUseReconcileDirectorySync,
    },
    Retained {
        reason: String,
    },
    Unknown {
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArtifactUseReconcileDirectorySync {
    Synced,
    Unconfirmed,
}

/// A stopped apply still returns every marker's outcome. The stop kind says
/// why later candidates were retained as unknown and whether an unlink had
/// already succeeded before the failure.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ArtifactUseReconcileApplyStop {
    pub(crate) kind: ArtifactUseReconcileApplyStopKind,
    pub(crate) marker_filename: String,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArtifactUseReconcileApplyStopKind {
    InventoryChanged,
    MarkerChanged,
    ProducerStillActive,
    ProcessProofUnknown,
    RegistryChanged,
    LayoutChanged,
    MarkerRemovalFailed,
    MarkerDirectorySyncFailed,
}

/// Result of applying one exact marker plan. A stopped result records safe
/// per-marker progress instead of hiding earlier unlinks behind an error.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ArtifactUseReconcileReport {
    pub(crate) plan_digest: String,
    pub(crate) outcomes: Vec<ArtifactUseReconcileMarkerOutcome>,
    pub(crate) stopped: Option<ArtifactUseReconcileApplyStop>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ArtifactUseLocations {
    primary_root: PathBuf,
    primary_identity: DirectoryIdentity,
    primary_volume_uuid: Option<[u8; 16]>,
    checkout_root: PathBuf,
    checkout_identity: DirectoryIdentity,
    checkout_volume_uuid: Option<[u8; 16]>,
    checkout_key: String,
    runtime_dir: PathBuf,
    layout_lock_path: PathBuf,
    lock_path: PathBuf,
    marker_dir: PathBuf,
}

// Test seam: runs once at the point a producer or reclaimer has finished
// initializing the layout and not yet opened the checkout lock, so a test can
// remove the layout in exactly that window.
#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_LAYOUT_INITIALIZED: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

/// How a legacy (schema 1) marker's mount-scoped device numbers are checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LegacyDevicePolicy {
    /// Live producers: both saved device numbers must equal the live mount.
    Exact,
    /// Explicit marker review. The primary device is proven afterwards by the
    /// registry or a spawn witness; the checkout device is accepted when a
    /// verified spawn witness saw it on this exact checkout root object.
    Review { checkout_device_witnessed: bool },
    /// A collector's inventory. A marker found here can only block the
    /// collector, never authorize removal, so a schema-1 marker is listed as
    /// this checkout's unresolved marker when everything but its saved device
    /// numbers matches. macOS renumbers mounts on remount; failing the whole
    /// inventory on that difference only hid the marker behind an error.
    Inventory,
}

/// Which checkout root object a marker must name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CheckoutObject {
    /// The checkout object live at this path now.
    Live,
    /// A cleaned predecessor's checkout object, proven removed before the
    /// live one was created; its saved spawn witness recorded these numbers.
    Retired { device: u64, inode: u64 },
}

/// A shared producer claim. Dropping this value releases only the advisory
/// lock; it never clears the durable marker. Callers must explicitly finish a
/// confirmed-not-started invocation or one whose process tree is quiescent.
#[derive(Debug)]
pub(crate) struct ArtifactUseProducer {
    _lock: super::SharedFileLock,
    marker_file: File,
    marker_path: PathBuf,
    marker: ArtifactUseMarker,
    marker_removed: bool,
    locations: ArtifactUseLocations,
}

/// Shared checkout reservation for one synchronous managed-work scope.
#[derive(Debug)]
pub(crate) struct ArtifactUseScope {
    _lock: super::SharedFileLock,
}

/// An exclusive reservation returned only when the full durable marker
/// inventory was readable and empty. It is a synchronization primitive, not
/// cleanup authority.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct ArtifactUseReclaimer {
    _lock: super::ExclusiveFileLock,
}

/// Write a `pre_dispatch` marker for `checkout` with no process identity,
/// its file last modified `age` ago (tests only: a leaked or a young marker).
#[cfg(test)]
pub(crate) fn write_pre_dispatch_marker_for_test(
    primary_root: &Path,
    checkout_root: &Path,
    nonce: &str,
    age: Duration,
) -> io::Result<PathBuf> {
    let path = write_running_marker_for_test(primary_root, checkout_root, nonce, None)?;
    let mut marker: ArtifactUseMarker =
        serde_json::from_slice(&fs::read(&path)?).map_err(io::Error::other)?;
    marker.phase = ArtifactUsePhase::PreDispatch;
    fs::write(
        &path,
        serde_json::to_vec(&marker).map_err(io::Error::other)?,
    )?;
    let file = fs::OpenOptions::new().write(true).open(&path)?;
    file.set_modified(
        std::time::SystemTime::now()
            .checked_sub(age)
            .unwrap_or(std::time::UNIX_EPOCH),
    )?;
    Ok(path)
}

/// Write a `running` marker for `checkout` with `process` as its producer
/// (tests only: a leaked or a live producer's marker). Returns its path.
#[cfg(test)]
pub(crate) fn write_running_marker_for_test(
    primary_root: &Path,
    checkout_root: &Path,
    nonce: &str,
    process: Option<ProcessStartIdentity>,
) -> io::Result<PathBuf> {
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    locations.ensure_marker_dir()?;
    let marker = ArtifactUseMarker {
        schema_version: LEGACY_MARKER_SCHEMA_VERSION,
        nonce: nonce.to_owned(),
        primary_root: path_text(&locations.primary_root)?,
        primary_device: locations.primary_identity.device,
        primary_inode: locations.primary_identity.inode,
        primary_volume_uuid: None,
        checkout_root: path_text(&locations.checkout_root)?,
        checkout_device: locations.checkout_identity.device,
        checkout_inode: locations.checkout_identity.inode,
        checkout_volume_uuid: None,
        checkout_key: locations.checkout_key.clone(),
        session_id: 1,
        invocation_id: "guarded-exec:1:00".into(),
        phase: ArtifactUsePhase::Running,
        process,
    };
    let path = locations.marker_dir.join(format!("{nonce}.json"));
    fs::write(
        &path,
        serde_json::to_vec(&marker).map_err(io::Error::other)?,
    )?;
    Ok(path)
}

#[cfg(test)]
pub(crate) fn apply_artifact_use_marker_reconciliation_with_after_unlink<F>(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    confirmed_digest: &str,
    after_unlink: F,
) -> io::Result<ArtifactUseReconcileReport>
where
    F: FnMut(&Path, &str),
{
    apply_artifact_use_marker_reconciliation_impl(
        primary_root,
        checkout_root,
        selected_session_id,
        cohort,
        registry,
        confirmed_digest,
        after_unlink,
    )
}

#[derive(Debug)]
enum ArtifactUseReconcileAttemptError {
    InventoryChanged(String),
    MarkerChanged(String),
    ProducerStillActive(String),
    ProcessProofUnknown(String),
    RegistryChanged(String),
    LayoutChanged(String),
    MarkerRemovalFailed(String),
    MarkerDirectorySyncFailed(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ReconcileMarkerRecord {
    filename: String,
    marker: ArtifactUseMarker,
    bytes: Vec<u8>,
    bytes_sha256: String,
    file_identity: DirectoryIdentity,
}

struct ArtifactUseReconcileClaim {
    locations: ArtifactUseLocations,
    marker_directory_identity: DirectoryIdentity,
    layout_lock_file: File,
    checkout_lock_file: File,
    _layout_lock: super::ExclusiveFileLock,
    _checkout_lock: super::ExclusiveFileLock,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProcessIdentityObservation {
    Absent,
    Same,
    Reused,
    Unknown,
}

/// Test support: leave a schema-1 marker for this checkout that saved device
/// numbers another mount used, as markers written before a remount do.
#[cfg(all(test, unix))]
pub(crate) fn write_renumbered_legacy_marker_for_test(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
) -> io::Result<()> {
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    if !locations.initialize_layout(ARTIFACT_LAYOUT_LOCK_WAIT)? {
        return Err(io::Error::other("artifact-use layout is busy"));
    }
    let nonce = next_nonce();
    let marker = ArtifactUseMarker {
        schema_version: LEGACY_MARKER_SCHEMA_VERSION,
        nonce: nonce.clone(),
        primary_root: path_text(&locations.primary_root)?,
        primary_device: locations.primary_identity.device.wrapping_add(7),
        primary_inode: locations.primary_identity.inode,
        primary_volume_uuid: None,
        checkout_root: path_text(&locations.checkout_root)?,
        checkout_device: locations.checkout_identity.device.wrapping_add(7),
        checkout_inode: locations.checkout_identity.inode,
        checkout_volume_uuid: None,
        checkout_key: locations.checkout_key.clone(),
        session_id,
        invocation_id: format!("test:{session_id}:renumbered"),
        phase: ArtifactUsePhase::PreDispatch,
        process: None,
    };
    let path = locations.marker_dir.join(format!("{nonce}.json"));
    let file = create_marker_file(&path)?;
    write_new_marker(&path, &file, &marker, &locations.marker_dir)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_or_single_link_replacement_reads_as_a_replaced_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.lock");
        fs::write(&path, b"").unwrap();
        let opened = File::open(&path).unwrap();
        let verify = |opened: &File| super::super::verify_named_lock_file(&path, opened);
        // A hard-linked lock is a persistent fault, not a race.
        let link = dir.path().join("alias");
        fs::hard_link(&path, &link).unwrap();
        let error = verify(&opened).unwrap_err();
        assert!(!lock_path_replaced(&path, &opened, &error), "{error}");
        fs::remove_file(&link).unwrap();
        // Another single-link inode at the path: replaced.
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"").unwrap();
        let error = verify(&opened).unwrap_err();
        assert!(lock_path_replaced(&path, &opened, &error), "{error}");
        // Missing: replaced.
        fs::remove_file(&path).unwrap();
        let error = verify(&opened).unwrap_err();
        assert!(lock_path_replaced(&path, &opened, &error), "{error}");
        // A directory (not a regular file) is a persistent fault too.
        fs::create_dir(&path).unwrap();
        let error = verify(&opened).unwrap_err();
        assert!(!lock_path_replaced(&path, &opened, &error), "{error}");
    }
    use std::process::{Command, Stdio};

    fn checkout(primary: &Path, name: &str) -> PathBuf {
        let path = primary.join(name);
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn reconciliation_plan_refuses_missing_layout_without_creating_it() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        assert!(resolve_existing_locations(primary.path(), &checkout).is_err());
        assert!(!primary.path().join(".aethyme").exists());
    }

    #[test]
    fn reconciliation_process_identity_rejects_invalid_or_unavailable_fields() {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return;
        }
        let valid_clock = if cfg!(target_os = "macos") {
            "macos_epoch_microseconds"
        } else {
            "linux_clock_ticks"
        };
        let mut process = ProcessStartIdentity {
            pid: 42,
            process_group: 42,
            start_time: Some(123),
            start_time_clock: valid_clock.into(),
        };
        assert!(validate_reconciliation_process_identity(&process).is_ok());
        process.process_group = 0;
        assert!(validate_reconciliation_process_identity(&process).is_err());
        process.process_group = 42;
        process.start_time = None;
        assert!(validate_reconciliation_process_identity(&process).is_err());
        process.start_time = Some(123);
        process.start_time_clock = "unavailable".into();
        assert!(validate_reconciliation_process_identity(&process).is_err());
    }

    #[test]
    fn reconciliation_start_token_and_group_proof_fail_closed() {
        let clock = "linux_clock_ticks";
        assert_eq!(
            classify_process_start_observation(Some(123), clock, Ok((Some(123), clock))),
            ProcessIdentityObservation::Same
        );
        assert_eq!(
            classify_process_start_observation(Some(123), clock, Ok((Some(124), clock))),
            ProcessIdentityObservation::Reused
        );
        assert_eq!(
            classify_process_start_observation(Some(123), clock, Ok((None, clock))),
            ProcessIdentityObservation::Unknown
        );
        assert_eq!(
            classify_process_start_observation(
                Some(123),
                clock,
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
            ),
            ProcessIdentityObservation::Unknown
        );
        assert!(process_and_group_proof_allows_removal(
            ProcessIdentityObservation::Absent,
            true
        ));
        assert!(process_and_group_proof_allows_removal(
            ProcessIdentityObservation::Reused,
            true
        ));
        assert!(!process_and_group_proof_allows_removal(
            ProcessIdentityObservation::Same,
            true
        ));
        assert!(!process_and_group_proof_allows_removal(
            ProcessIdentityObservation::Unknown,
            true
        ));
        assert!(!process_and_group_proof_allows_removal(
            ProcessIdentityObservation::Absent,
            false
        ));
    }

    fn begin(
        primary: &Path,
        checkout: &Path,
        session: i64,
        invocation: &str,
    ) -> ArtifactUseProducer {
        match begin_artifact_use(primary, checkout, session, invocation).unwrap() {
            ArtifactUseAdmission::Admitted(producer) => *producer,
            ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        }
    }

    fn marker(locations: &ArtifactUseLocations, nonce: String) -> ArtifactUseMarker {
        ArtifactUseMarker {
            schema_version: LEGACY_MARKER_SCHEMA_VERSION,
            nonce,
            primary_root: path_text(&locations.primary_root).unwrap(),
            primary_device: locations.primary_identity.device,
            primary_inode: locations.primary_identity.inode,
            primary_volume_uuid: None,
            checkout_root: path_text(&locations.checkout_root).unwrap(),
            checkout_device: locations.checkout_identity.device,
            checkout_inode: locations.checkout_identity.inode,
            checkout_volume_uuid: None,
            checkout_key: locations.checkout_key.clone(),
            session_id: 99,
            invocation_id: "test:99:invocation".into(),
            phase: ArtifactUsePhase::PreDispatch,
            process: None,
        }
    }

    fn stable_marker(locations: &ArtifactUseLocations, nonce: String) -> ArtifactUseMarker {
        let mut marker = marker(locations, nonce);
        marker.schema_version = STABLE_MARKER_SCHEMA_VERSION;
        marker.primary_volume_uuid = Some([0x11; 16]);
        marker.checkout_volume_uuid = Some([0x22; 16]);
        marker
    }

    #[test]
    fn marker_v2_accepts_device_drift_with_matching_stable_volume_uuids() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.primary_volume_uuid = Some([0x11; 16]);
        locations.checkout_volume_uuid = Some([0x22; 16]);
        let mut marker = stable_marker(&locations, "stable-v2".into());
        marker.primary_device += 1;
        marker.checkout_device += 1;

        assert_eq!(
            marker_identity_mismatch(&locations, &marker, LegacyDevicePolicy::Exact),
            None
        );
        locations.marker_for(&marker).unwrap();
    }

    #[test]
    fn marker_v2_requires_exact_paths_inodes_and_both_volume_uuids() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.primary_volume_uuid = Some([0x11; 16]);
        locations.checkout_volume_uuid = Some([0x22; 16]);
        let marker = stable_marker(&locations, "stable-v2".into());

        let mut changed = marker.clone();
        changed.primary_device += 1;
        changed.primary_volume_uuid = Some([0x33; 16]);
        assert_eq!(
            marker_identity_mismatch(&locations, &changed, LegacyDevicePolicy::Exact),
            Some("artifact-use marker primary stable volume UUID does not match")
        );

        let mut changed = marker.clone();
        changed.checkout_device += 1;
        changed.checkout_volume_uuid = Some([0x44; 16]);
        assert_eq!(
            marker_identity_mismatch(&locations, &changed, LegacyDevicePolicy::Exact),
            Some("artifact-use marker checkout stable volume UUID does not match")
        );

        let mut missing_current_primary_uuid = locations.clone();
        missing_current_primary_uuid.primary_volume_uuid = None;
        assert_eq!(
            marker_identity_mismatch(
                &missing_current_primary_uuid,
                &marker,
                LegacyDevicePolicy::Exact
            ),
            Some("artifact-use marker primary stable volume UUID does not match")
        );

        let mut missing_current_checkout_uuid = locations.clone();
        missing_current_checkout_uuid.checkout_volume_uuid = None;
        assert_eq!(
            marker_identity_mismatch(
                &missing_current_checkout_uuid,
                &marker,
                LegacyDevicePolicy::Exact
            ),
            Some("artifact-use marker checkout stable volume UUID does not match")
        );

        let mut replaced_primary = marker.clone();
        replaced_primary.primary_inode += 1;
        assert_eq!(
            marker_identity_mismatch(&locations, &replaced_primary, LegacyDevicePolicy::Exact),
            Some("artifact-use marker primary root inode does not match")
        );

        let mut replaced_checkout = marker.clone();
        replaced_checkout.checkout_inode += 1;
        assert_eq!(
            marker_identity_mismatch(&locations, &replaced_checkout, LegacyDevicePolicy::Exact),
            Some("artifact-use marker checkout root inode does not match")
        );

        let mut changed_path = marker.clone();
        changed_path.primary_root.push_str("-alias");
        assert_eq!(
            marker_identity_mismatch(&locations, &changed_path, LegacyDevicePolicy::Exact),
            Some("artifact-use marker primary root path does not match")
        );

        let mut changed_path = marker;
        changed_path.checkout_root.push_str("-alias");
        assert_eq!(
            marker_identity_mismatch(&locations, &changed_path, LegacyDevicePolicy::Exact),
            Some("artifact-use marker checkout root path does not match")
        );
    }

    #[test]
    fn marker_schema_and_volume_uuid_shapes_fail_closed() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.primary_volume_uuid = Some([0x11; 16]);
        locations.checkout_volume_uuid = Some([0x22; 16]);

        let mut malformed = marker(&locations, "v1-with-uuid".into());
        malformed.primary_volume_uuid = Some([0x11; 16]);
        assert_eq!(
            marker_identity_mismatch(&locations, &malformed, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema 1 must not contain stable volume UUIDs")
        );

        let valid_v2 = stable_marker(&locations, "stable-v2".into());
        let mut missing_primary = valid_v2.clone();
        missing_primary.primary_volume_uuid = None;
        assert_eq!(
            marker_identity_mismatch(&locations, &missing_primary, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs")
        );

        let mut missing_checkout = valid_v2.clone();
        missing_checkout.checkout_volume_uuid = None;
        assert_eq!(
            marker_identity_mismatch(&locations, &missing_checkout, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs")
        );

        let mut zero_primary = valid_v2.clone();
        zero_primary.primary_volume_uuid = Some([0; 16]);
        assert_eq!(
            marker_identity_mismatch(&locations, &zero_primary, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs")
        );

        let mut zero_checkout = valid_v2;
        zero_checkout.checkout_volume_uuid = Some([0; 16]);
        assert_eq!(
            marker_identity_mismatch(&locations, &zero_checkout, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs")
        );

        let mut unknown_schema = marker(&locations, "unknown-schema".into());
        unknown_schema.schema_version = 3;
        assert_eq!(
            marker_identity_mismatch(&locations, &unknown_schema, LegacyDevicePolicy::Exact),
            Some("artifact-use marker schema version is unsupported")
        );
    }

    #[test]
    fn marker_v1_fallback_remains_device_strict_when_uuid_capture_is_available() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.primary_volume_uuid = Some([0x11; 16]);
        locations.checkout_volume_uuid = Some([0x22; 16]);
        let marker = marker(&locations, "legacy-v1".into());
        locations.marker_for(&marker).unwrap();

        let mut changed_primary_device = marker.clone();
        changed_primary_device.primary_device += 1;
        assert_eq!(
            marker_identity_mismatch(
                &locations,
                &changed_primary_device,
                LegacyDevicePolicy::Exact
            ),
            Some("artifact-use marker primary root device does not match")
        );

        let mut changed_checkout_device = marker;
        changed_checkout_device.checkout_device += 1;
        assert_eq!(
            marker_identity_mismatch(
                &locations,
                &changed_checkout_device,
                LegacyDevicePolicy::Exact
            ),
            Some("artifact-use marker checkout root device does not match")
        );
    }

    #[test]
    fn new_marker_uses_v2_only_with_two_nonzero_volume_uuids() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.primary_volume_uuid = None;
        locations.checkout_volume_uuid = None;
        assert_eq!(
            locations.new_marker_volume_evidence(),
            (LEGACY_MARKER_SCHEMA_VERSION, None, None)
        );

        locations.primary_volume_uuid = Some([0x11; 16]);
        assert_eq!(
            locations.new_marker_volume_evidence(),
            (LEGACY_MARKER_SCHEMA_VERSION, None, None)
        );

        locations.primary_volume_uuid = None;
        locations.checkout_volume_uuid = Some([0x22; 16]);
        assert_eq!(
            locations.new_marker_volume_evidence(),
            (LEGACY_MARKER_SCHEMA_VERSION, None, None)
        );

        locations.primary_volume_uuid = Some([0x11; 16]);
        assert_eq!(
            locations.new_marker_volume_evidence(),
            (
                STABLE_MARKER_SCHEMA_VERSION,
                Some([0x11; 16]),
                Some([0x22; 16])
            )
        );

        locations.primary_volume_uuid = Some([0; 16]);
        assert_eq!(
            locations.new_marker_volume_evidence(),
            (LEGACY_MARKER_SCHEMA_VERSION, None, None)
        );
    }

    #[test]
    fn marker_serialization_preserves_the_v1_and_v2_wire_shapes() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let v1 = marker(&locations, "legacy-v1".into());
        let v1_json = serde_json::to_value(&v1).unwrap();
        assert!(v1_json.get("primary_volume_uuid").is_none());
        assert!(v1_json.get("checkout_volume_uuid").is_none());
        assert_eq!(
            serde_json::from_value::<ArtifactUseMarker>(v1_json).unwrap(),
            v1
        );

        let mut v2_locations = locations;
        v2_locations.primary_volume_uuid = Some([0x11; 16]);
        v2_locations.checkout_volume_uuid = Some([0x22; 16]);
        let v2 = stable_marker(&v2_locations, "stable-v2".into());
        let v2_json = serde_json::to_value(&v2).unwrap();
        assert_eq!(v2_json["schema_version"], STABLE_MARKER_SCHEMA_VERSION);
        assert_eq!(
            v2_json["primary_volume_uuid"],
            serde_json::to_value([0x11_u8; 16]).unwrap()
        );
        assert_eq!(
            v2_json["checkout_volume_uuid"],
            serde_json::to_value([0x22_u8; 16]).unwrap()
        );
        assert_eq!(
            serde_json::from_value::<ArtifactUseMarker>(v2_json.clone()).unwrap(),
            v2
        );

        let mut missing_uuid = v2_json.clone();
        missing_uuid
            .as_object_mut()
            .unwrap()
            .remove("primary_volume_uuid");
        let missing_uuid_marker =
            serde_json::from_value::<ArtifactUseMarker>(missing_uuid).unwrap();
        assert_eq!(
            marker_identity_mismatch(
                &v2_locations,
                &missing_uuid_marker,
                LegacyDevicePolicy::Exact
            ),
            Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs")
        );

        let mut malformed_uuid = v2_json;
        malformed_uuid["primary_volume_uuid"] = serde_json::json!([1, 2]);
        assert!(serde_json::from_value::<ArtifactUseMarker>(malformed_uuid).is_err());
    }

    #[test]
    fn producer_marker_is_durable_before_dispatch_and_shared_per_checkout() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let producer = begin(primary.path(), &checkout, 11, "gate:11:test");
        let second_session = begin(primary.path(), &checkout, 12, "exec:12:same-root");
        let marker_path = producer.marker_path.clone();
        let marker = read_marker_file(&marker_path).unwrap();
        assert_eq!(marker.phase, ArtifactUsePhase::PreDispatch);
        assert_eq!(marker.session_id, 11);
        assert_eq!(marker.invocation_id, "gate:11:test");
        assert_eq!(
            producer.marker.checkout_key,
            second_session.marker.checkout_key
        );
        assert_eq!(
            marker.checkout_root,
            checkout.canonicalize().unwrap().display().to_string()
        );

        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        drop(producer);
        drop(second_session);
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. })
        ));
    }

    /// A gate-like child: its own process group, so the group id is its PID.
    #[cfg(unix)]
    fn spawn_group_leader(script: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    fn wait_for_group_absent(group: i32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !crate::gates::gate_process_group_absent(group) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_reaped_child_without_identity_clears_its_marker() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 31, "gate:31:capture-failure");
        let mut child = spawn_group_leader("sleep 60");
        let group = child.id() as i32;
        FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(true));
        let started = producer.mark_process_started(&child, group);
        FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(false));
        assert!(started.is_err());
        assert!(!producer.has_process_identity());
        assert_eq!(
            read_marker_file(&producer.marker_path).unwrap().phase,
            ArtifactUsePhase::PreDispatch,
            "the file stays pre_dispatch after the failed capture"
        );
        // The gate's own settlement: kill, reap, group absent.
        // SAFETY: killpg takes plain integers; the group is this test\'s own child.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
        child.wait().unwrap();
        wait_for_group_absent(group);

        producer.finish_reaped_without_identity(&mut child).unwrap();
        assert!(!producer.marker_path.exists());
        assert!(
            producer.finish_reaped_without_identity(&mut child).is_err(),
            "a settled marker is not settled twice"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreaped_child_or_a_present_group_keeps_the_marker() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 32, "gate:32:capture-failure");

        // Not reaped yet.
        let mut live = spawn_group_leader("sleep 60");
        let error = producer
            .finish_reaped_without_identity(&mut live)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(producer.marker_path.is_file());
        // SAFETY: killpg takes plain integers; the group is this test\'s own child.
        unsafe {
            libc::killpg(live.id() as i32, libc::SIGKILL);
        }
        live.wait().unwrap();

        // The leader is reaped but a descendant keeps the group present.
        let mut leader = spawn_group_leader("sleep 60 & exit 0");
        let group = leader.id() as i32;
        leader.wait().unwrap();
        let error = producer
            .finish_reaped_without_identity(&mut leader)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(producer.marker_path.is_file());
        // SAFETY: killpg takes plain integers; the group is this test\'s own child.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_producer_with_an_identity_is_not_cleared_without_one() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 33, "gate:33:identified");
        let mut child = spawn_group_leader("exit 0");
        let group = child.id() as i32;
        producer.mark_process_started(&child, group).unwrap();
        child.wait().unwrap();
        wait_for_group_absent(group);
        assert!(producer.has_process_identity());
        assert!(producer.finish_reaped_without_identity(&mut child).is_err());
        assert!(producer.marker_path.is_file());
        producer.finish_verified_quiescence(&mut child).unwrap();
    }

    #[test]
    fn concurrent_first_producers_serialize_layout_initialization() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let workers = (21..23)
            .map(|session_id| {
                let primary_root = primary.path().to_path_buf();
                let checkout_root = checkout.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let mut producer = begin(
                        &primary_root,
                        &checkout_root,
                        session_id,
                        &format!("test:{session_id}:layout-race"),
                    );
                    producer.finish_not_started().unwrap();
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        for worker in workers {
            worker.join().unwrap();
        }
    }

    #[test]
    fn producer_admission_defers_while_exclusive_reclaimer_reservation_is_held() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let reservation = match try_artifact_use_reclaimer(primary.path(), &checkout).unwrap() {
            ArtifactUseReclaimTry::Acquired(reservation) => reservation,
            blocked => {
                panic!("empty checkout should reserve after complete inventory: {blocked:?}")
            }
        };
        let error = begin_artifact_use(primary.path(), &checkout, 23, "test:23:contended")
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        drop(reservation);

        let mut producer = begin(primary.path(), &checkout, 24, "test:24:resumed");
        producer.finish_not_started().unwrap();
    }

    #[test]
    fn synchronous_scope_holds_checkout_admission_across_child_markers() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let scope = match begin_artifact_use_scope(primary.path(), &checkout).unwrap() {
            ArtifactUseScopeAdmission::Admitted(scope) => scope,
            ArtifactUseScopeAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };
        let mut child = begin(primary.path(), &checkout, 29, "prepare-step:29:nested");
        child.finish_not_started().unwrap();
        drop(child);

        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        drop(scope);
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[test]
    fn process_binding_is_single_use_and_settlement_is_terminal() {
        use std::os::unix::process::CommandExt;

        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 25, "test:25:single-dispatch");

        let mut first_command = Command::new("/bin/cat");
        first_command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let first_child = first_command.spawn().unwrap();
        let first_group = i32::try_from(first_child.id()).unwrap();
        let mut first = TestProcessGroupChild::new(first_child, first_group);
        assert!(first.child.try_wait().unwrap().is_none());

        producer
            .mark_process_started(&first.child, first_group)
            .unwrap();
        let original_bytes = fs::read(&producer.marker_path).unwrap();
        let original_process = producer.marker.process.clone().unwrap();

        assert!(
            producer
                .mark_process_started(&first.child, first_group)
                .is_err()
        );
        assert_eq!(fs::read(&producer.marker_path).unwrap(), original_bytes);

        let mut second_command = Command::new("/bin/cat");
        second_command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let second_child = second_command.spawn().unwrap();
        let second_group = i32::try_from(second_child.id()).unwrap();
        let mut second = TestProcessGroupChild::new(second_child, second_group);
        assert!(second.child.try_wait().unwrap().is_none());
        assert!(
            producer
                .mark_process_started(&second.child, second_group)
                .is_err()
        );
        assert_eq!(fs::read(&producer.marker_path).unwrap(), original_bytes);
        assert_eq!(producer.marker.process.as_ref(), Some(&original_process));

        assert!(!second.kill_leader().unwrap().success());
        assert!(!first.kill_leader().unwrap().success());
        producer
            .finish_verified_quiescence(&mut first.child)
            .unwrap();
        assert!(!producer.marker_path.exists());

        assert!(
            producer
                .mark_process_started(&first.child, first_group)
                .is_err()
        );
        assert!(
            producer
                .finish_verified_quiescence(&mut first.child)
                .is_err()
        );
        assert!(producer.finish_not_started().is_err());
        assert!(!producer.marker_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn checkout_aliases_resolve_to_the_same_artifact_use_key() {
        use std::os::unix::fs::symlink;

        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let alias = primary.path().join("checkout-alias");
        symlink(&checkout, &alias).unwrap();

        let mut first = begin(primary.path(), &checkout, 18, "test:18:canonical");
        let mut second = begin(primary.path(), &alias, 19, "test:19:alias");
        assert_eq!(first.marker.checkout_key, second.marker.checkout_key);
        assert_eq!(first.marker.checkout_root, second.marker.checkout_root);
        first.finish_not_started().unwrap();
        second.finish_not_started().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn different_checkout_does_not_wait_and_unbound_fast_exit_clears_with_owned_child_proof() {
        let primary = tempfile::tempdir().unwrap();
        let first_checkout = checkout(primary.path(), "first");
        let second_checkout = checkout(primary.path(), "second");
        let mut producer = begin(primary.path(), &first_checkout, 12, "prepare:12:deps");
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("true");
        command.process_group(0);
        let mut child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        producer
            .mark_process_started(&child, process_group)
            .unwrap();
        let process = producer.marker.process.as_mut().unwrap();
        process.start_time = None;
        process.start_time_clock = "unavailable".into();
        producer.persist_marker().unwrap();
        let unrelated = try_artifact_use_reclaimer(primary.path(), &second_checkout).unwrap();
        assert!(matches!(unrelated, ArtifactUseReclaimTry::Acquired(_)));

        child.wait().unwrap();
        producer.finish_verified_quiescence(&mut child).unwrap();
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &first_checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        drop(producer);
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &first_checkout).unwrap(),
            ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[test]
    fn confirmed_not_started_removes_the_marker_without_poisoning_future_admission() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 13, "exec:13:unavailable");
        producer.finish_not_started().unwrap();
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        drop(producer);
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    struct TestProcessGroupChild {
        child: std::process::Child,
        process_group: i32,
        member: Option<ProcessStartIdentity>,
        leader_reaped: bool,
    }

    #[cfg(unix)]
    impl TestProcessGroupChild {
        fn new(child: std::process::Child, process_group: i32) -> Self {
            Self {
                child,
                process_group,
                member: None,
                leader_reaped: false,
            }
        }

        fn wait_for_ready_member(&mut self, timeout: Duration) -> io::Result<ProcessStartIdentity> {
            let line = read_test_child_handshake(
                self.child.stdout.as_mut().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "test child has no stdout pipe")
                })?,
                timeout,
            )?;
            let identity = parse_test_child_identity(&line)?;
            if identity.process_group != self.process_group {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "producer child handshake named a different process group",
                ));
            }
            if identity.start_time.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "test child process start identity could not be bound",
                ));
            }
            self.member = Some(identity.clone());
            Ok(identity)
        }

        fn kill_leader(&mut self) -> io::Result<std::process::ExitStatus> {
            self.child.kill()?;
            let status = wait_for_test_child(&mut self.child, Duration::from_secs(2))?;
            self.leader_reaped = true;
            Ok(status)
        }
    }

    #[cfg(unix)]
    fn read_test_child_handshake(
        stdout: &mut std::process::ChildStdout,
        timeout: Duration,
    ) -> io::Result<String> {
        use std::os::fd::AsRawFd;

        let deadline = Instant::now() + timeout;
        let mut buffered = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "producer child ready handshake timed out",
                ));
            }
            let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            let mut descriptor = libc::pollfd {
                fd: stdout.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll reads one valid descriptor and writes readiness into
            // the local `descriptor`; it does not signal or modify the child.
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
            if ready == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "producer child ready handshake timed out",
                ));
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(error);
            }

            let mut chunk = [0_u8; 256];
            match stdout.read(&mut chunk) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "producer child exited before its ready handshake",
                    ));
                }
                Ok(read) => {
                    buffered.extend_from_slice(&chunk[..read]);
                    while let Some(end) = buffered.iter().position(|byte| *byte == b'\n') {
                        let line = String::from_utf8_lossy(&buffered[..end]).trim().to_owned();
                        buffered.drain(..=end);
                        if line.starts_with("artifact-use-ready:") {
                            return Ok(line);
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    #[cfg(unix)]
    fn parse_test_child_identity(line: &str) -> io::Result<ProcessStartIdentity> {
        let payload = line.strip_prefix("artifact-use-ready:").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid producer child handshake",
            )
        })?;
        let mut parts = payload.split(':');
        let pid = parts
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing child PID"))?
            .parse::<i32>()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let process_group = parts
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing process group"))?
            .parse::<i32>()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if parts.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected fields in producer child handshake",
            ));
        }
        ProcessStartIdentity::capture(pid, process_group)
    }

    #[cfg(unix)]
    impl Drop for TestProcessGroupChild {
        fn drop(&mut self) {
            if !self.leader_reaped {
                // SAFETY: the child is still unreaped, so its process-group ID
                // cannot have been released and reused.
                let _ = unsafe { libc::killpg(self.process_group, libc::SIGKILL) };
                let _ = self.child.kill();
                let _ = wait_for_test_child(&mut self.child, Duration::from_secs(2));
            } else if let Some(member) = self.member.as_ref() {
                let still_same_member =
                    ProcessStartIdentity::capture(member.pid, member.process_group)
                        .is_ok_and(|current| current == *member);
                if still_same_member {
                    // SAFETY: the captured start token still identifies the
                    // test-owned group member, so this group ID cannot name a
                    // replacement group yet.
                    let _ = unsafe { libc::killpg(self.process_group, libc::SIGKILL) };
                }
            }
        }
    }

    #[cfg(unix)]
    fn wait_for_test_child(
        child: &mut std::process::Child,
        timeout: Duration,
    ) -> io::Result<std::process::ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "test child did not exit within its bounded cleanup window",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    #[expect(
        clippy::zombie_processes,
        reason = "the bounded nested child intentionally outlives its killed producer; the parent verifies its marker and kills the owned group"
    )]
    fn process_death_leaves_the_durable_marker_for_reconciliation() {
        const CHILD: &str = "AETHYME_ARTIFACT_USE_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let primary =
                PathBuf::from(std::env::var_os("AETHYME_ARTIFACT_USE_TEST_PRIMARY").unwrap());
            let checkout =
                PathBuf::from(std::env::var_os("AETHYME_ARTIFACT_USE_TEST_CHECKOUT").unwrap());
            let mut producer = begin(&primary, &checkout, 15, "test:15:process-death");
            let mut command = Command::new("/bin/sleep");
            command.arg("30");
            let command_child = command.spawn().unwrap();
            // SAFETY: getpgrp takes no pointers and reads this process's group ID.
            let process_group = unsafe { libc::getpgrp() };
            let process =
                ProcessStartIdentity::capture(command_child.id() as i32, process_group).unwrap();
            producer
                .mark_process_started(&command_child, process_group)
                .unwrap();
            println!(
                "artifact-use-ready:{}:{}",
                process.pid, process.process_group
            );
            io::stdout().flush().unwrap();
            let mut byte = [0_u8; 1];
            let _ = io::stdin().read(&mut byte);
            return;
        }

        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        use std::os::unix::process::CommandExt;
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg("process_death_leaves_the_durable_marker_for_reconciliation")
            .arg("--nocapture")
            .env(CHILD, "1")
            .env("AETHYME_ARTIFACT_USE_TEST_PRIMARY", primary.path())
            .env("AETHYME_ARTIFACT_USE_TEST_CHECKOUT", &checkout)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .process_group(0);
        let child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        let mut guarded = TestProcessGroupChild::new(child, process_group);
        let child_member = guarded
            .wait_for_ready_member(Duration::from_secs(5))
            .unwrap();
        let status = guarded.kill_leader().unwrap();
        assert!(!status.success(), "the producer process should be killed");

        let markers = match try_artifact_use_reclaimer(primary.path(), &checkout).unwrap() {
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                markers,
                ..
            }) => markers,
            other => panic!("producer death should leave an unknown marker, got {other:?}"),
        };
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].phase, ArtifactUsePhase::Running);
        let process = markers[0].process.as_ref().unwrap();
        assert_ne!(process.pid as u32, std::process::id());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(process.start_time.is_some());
        assert_eq!(process, &child_member);
        assert_eq!(
            ProcessStartIdentity::capture(process.pid, process.process_group).unwrap(),
            child_member
        );
    }

    #[test]
    fn marker_inventory_fails_closed_on_malformed_and_over_limit_entries() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        locations.ensure_marker_dir().unwrap();
        fs::write(locations.marker_dir.join("bad.json"), b"not-json").unwrap();
        assert!(try_artifact_use_reclaimer(primary.path(), &checkout).is_err());

        fs::remove_file(locations.marker_dir.join("bad.json")).unwrap();
        for index in 0..=MAX_MARKERS_PER_CHECKOUT {
            let marker = marker(&locations, format!("bounded-{index}"));
            let path = locations.marker_dir.join(format!("{}.json", marker.nonce));
            fs::write(path, serde_json::to_vec(&marker).unwrap()).unwrap();
        }
        let error = try_artifact_use_reclaimer(primary.path(), &checkout).unwrap_err();
        assert!(error.to_string().contains("exceeded its cap"));
    }

    /// The idle strip's lock check passes a `running` marker whose producer
    /// is proved gone, and still blocks on one without a process identity
    /// (or a pre-dispatch one); the plain reclaimer blocks on both.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_exited_producer_marker_does_not_keep_an_idle_checkout() {
        use std::os::unix::process::CommandExt;
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let mut child = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let identity = ProcessStartIdentity::capture(pid, pid).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !crate::gates::gate_process_group_absent(pid) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut exited = marker(&locations, "exited-producer".into());
        exited.phase = ArtifactUsePhase::Running;
        exited.process = Some(identity);
        write_inventory_marker(&locations, &exited);

        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. })
        ));
        let (attempt, passed) =
            try_artifact_use_reclaimer_past_exited_producers(primary.path(), &checkout).unwrap();
        assert!(
            matches!(attempt, ArtifactUseReclaimTry::Acquired(_)),
            "{attempt:?}"
        );
        assert_eq!(passed, 1);
        drop(attempt);
        assert!(
            locations.marker_dir.join("exited-producer.json").is_file(),
            "the marker is never removed here"
        );

        // A marker without a process identity still blocks.
        write_inventory_marker(&locations, &marker(&locations, "no-identity".into()));
        let (attempt, passed) =
            try_artifact_use_reclaimer_past_exited_producers(primary.path(), &checkout).unwrap();
        assert!(
            matches!(
                attempt,
                ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { ref markers, .. })
                    if markers.len() == 1
            ),
            "{attempt:?}"
        );
        assert_eq!(passed, 1);
    }

    /// The proof that a producer is gone includes its process group: a leader
    /// that exited while a descendant keeps the group alive still blocks, and
    /// a reused PID passes only once the group is absent too.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_live_process_group_keeps_a_marker_whose_leader_is_gone_or_reused() {
        use std::os::unix::process::CommandExt;
        let kill_group = |pgid: i32| {
            // SAFETY: SIGKILL to the test's own process group.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !crate::gates::gate_process_group_absent(pgid)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let blocked = || {
            let (attempt, passed) =
                try_artifact_use_reclaimer_past_exited_producers(primary.path(), &checkout)
                    .unwrap();
            (
                matches!(attempt, ArtifactUseReclaimTry::Acquired(_)),
                passed,
            )
        };

        // The leader exits; its backgrounded child keeps the group alive.
        let mut leader = Command::new("sh")
            .args(["-c", "sleep 30 & read x"])
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = i32::try_from(leader.id()).unwrap();
        let identity = ProcessStartIdentity::capture(pgid, pgid).unwrap();
        drop(leader.stdin.take());
        leader.wait().unwrap();
        assert!(!crate::gates::gate_process_group_absent(pgid));
        let mut orphaned = marker(&locations, "leader-gone".into());
        orphaned.phase = ArtifactUsePhase::Running;
        orphaned.process = Some(identity);
        write_inventory_marker(&locations, &orphaned);
        assert_eq!(blocked(), (false, 0), "a live group keeps the marker");
        kill_group(pgid);
        assert_eq!(blocked(), (true, 1), "an absent group releases it");
        fs::remove_file(locations.marker_dir.join("leader-gone.json")).unwrap();

        // A PID whose start token differs reads Reused: held while its group
        // lives, passed once the group is gone.
        let mut other = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = i32::try_from(other.id()).unwrap();
        let mut reused_identity = ProcessStartIdentity::capture(pid, pid).unwrap();
        reused_identity.start_time = reused_identity.start_time.map(|token| token + 1);
        assert_eq!(
            observe_process_identity(&reused_identity),
            ProcessIdentityObservation::Reused
        );
        let mut reused = marker(&locations, "reused".into());
        reused.phase = ArtifactUsePhase::Running;
        reused.process = Some(reused_identity);
        write_inventory_marker(&locations, &reused);
        assert_eq!(blocked(), (false, 0), "a reused PID alone is not proof");
        other.kill().unwrap();
        other.wait().unwrap();
        kill_group(pid);
        assert_eq!(blocked(), (true, 1));
    }

    fn write_inventory_marker(locations: &ArtifactUseLocations, marker: &ArtifactUseMarker) {
        locations.ensure_marker_dir().unwrap();
        let path = locations.marker_dir.join(format!("{}.json", marker.nonce));
        fs::write(path, serde_json::to_vec(marker).unwrap()).unwrap();
    }

    fn renumbered_legacy_marker(locations: &ArtifactUseLocations) -> ArtifactUseMarker {
        let mut marker = marker(locations, "renumbered-legacy".into());
        marker.primary_device += 7;
        marker.checkout_device += 7;
        marker
    }

    /// Rule `legacy_marker_device_renumber`: a schema-1 marker whose only
    /// difference is its saved device numbers is listed as this checkout's
    /// unresolved marker, so the collector still blocks, instead of failing
    /// the inventory with "device does not match".
    #[test]
    fn inventory_lists_a_renumbered_legacy_marker_as_an_unresolved_blocker() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let marker = renumbered_legacy_marker(&locations);
        write_inventory_marker(&locations, &marker);

        match try_artifact_use_reclaimer(primary.path(), &checkout).unwrap() {
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                markers,
                legacy_device_renumbered,
            }) => {
                assert_eq!(markers, vec![marker]);
                assert_eq!(legacy_device_renumbered, 1);
            }
            other => panic!("a renumbered legacy marker must still block, got {other:?}"),
        }
    }

    #[test]
    fn inventory_counts_only_markers_whose_devices_actually_differ() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        write_inventory_marker(&locations, &marker(&locations, "exact-legacy".into()));

        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                legacy_device_renumbered: 0,
                ..
            })
        ));
    }

    /// Each non-device condition of the inventory rule still fails closed.
    #[test]
    fn inventory_rule_still_requires_paths_inodes_key_and_nonce() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let renumbered = renumbered_legacy_marker(&locations);
        type MarkerChange = fn(&mut ArtifactUseMarker);
        let cases: [(&str, MarkerChange); 5] = [
            (
                "artifact-use marker primary root inode does not match",
                |marker| marker.primary_inode += 1,
            ),
            (
                "artifact-use marker checkout root inode does not match",
                |marker| marker.checkout_inode += 1,
            ),
            (
                "artifact-use marker primary root path does not match",
                |marker| marker.primary_root.push_str("-alias"),
            ),
            (
                "artifact-use marker checkout root path does not match",
                |marker| marker.checkout_root.push_str("-alias"),
            ),
            (
                "artifact-use marker checkout key does not match",
                |marker| marker.checkout_key.push('0'),
            ),
        ];
        for (expected, change) in cases {
            let mut marker = renumbered.clone();
            change(&mut marker);
            assert_eq!(
                marker_identity_mismatch(&locations, &marker, LegacyDevicePolicy::Inventory),
                Some(expected),
                "{expected}"
            );
            write_inventory_marker(&locations, &marker);
            assert!(
                try_artifact_use_reclaimer(primary.path(), &checkout).is_err(),
                "{expected} must still fail the inventory"
            );
            fs::remove_file(locations.marker_dir.join(format!("{}.json", marker.nonce))).unwrap();
        }

        let mut wrong_nonce = renumbered;
        wrong_nonce.nonce = "other-nonce".into();
        locations.ensure_marker_dir().unwrap();
        fs::write(
            locations.marker_dir.join("renumbered-legacy.json"),
            serde_json::to_vec(&wrong_nonce).unwrap(),
        )
        .unwrap();
        assert!(try_artifact_use_reclaimer(primary.path(), &checkout).is_err());
    }

    /// Live producers keep the exact device comparison for schema 1.
    #[test]
    fn producers_still_compare_legacy_devices_exactly() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let marker = renumbered_legacy_marker(&locations);
        assert_eq!(
            marker_identity_mismatch(&locations, &marker, LegacyDevicePolicy::Exact),
            Some("artifact-use marker primary root device does not match")
        );
        assert!(locations.marker_for(&marker).is_err());
    }

    /// A different volume at the same path with equal inode numbers: a
    /// schema-2 marker naming another volume UUID never enters the inventory.
    #[test]
    fn inventory_refuses_a_marker_from_a_different_volume_with_equal_inodes() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let mut marker = marker(&locations, "other-volume".into());
        marker.schema_version = STABLE_MARKER_SCHEMA_VERSION;
        marker.primary_volume_uuid = Some([0x5c; 16]);
        marker.checkout_volume_uuid = Some([0x5d; 16]);
        assert_ne!(locations.primary_volume_uuid, marker.primary_volume_uuid);
        assert!(
            marker_identity_mismatch(&locations, &marker, LegacyDevicePolicy::Inventory).is_some()
        );
        write_inventory_marker(&locations, &marker);
        assert!(try_artifact_use_reclaimer(primary.path(), &checkout).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn lock_path_symlink_is_refused_without_touching_its_target() {
        use std::os::unix::fs::symlink;

        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let target = primary.path().join("lock-target");
        fs::write(&target, b"preserve").unwrap();
        symlink(&target, &locations.lock_path).unwrap();

        assert!(begin_artifact_use(primary.path(), &checkout, 14, "exec:14:link").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_held_lock_inode_cannot_hide_its_live_marker() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let locations = ArtifactUseLocations::resolve(primary.path(), &checkout).unwrap();
        let producer = begin(primary.path(), &checkout, 16, "gate:16:replacement");
        let displaced = locations.runtime_dir.join("displaced.lock");
        fs::rename(&locations.lock_path, &displaced).unwrap();
        fs::write(&locations.lock_path, b"replacement inode").unwrap();

        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. })
        ));
        drop(producer);
        assert!(displaced.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_marker_name_never_unlinks_its_new_target() {
        use std::os::unix::fs::symlink;

        let primary = tempfile::tempdir().unwrap();
        let checkout = checkout(primary.path(), "checkout");
        let mut producer = begin(primary.path(), &checkout, 17, "exec:17:replacement");
        let target = primary.path().join("marker-target");
        fs::write(&target, b"preserve").unwrap();
        let displaced = producer.marker_path.with_extension("displaced");
        fs::rename(&producer.marker_path, &displaced).unwrap();
        symlink(&target, &producer.marker_path).unwrap();

        assert!(producer.finish_not_started().is_err());
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        drop(producer);
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
        assert!(try_artifact_use_reclaimer(primary.path(), &checkout).is_err());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn process_start_identity_names_the_current_process() {
        // SAFETY: getpgrp takes no pointers and reads this process's group ID.
        let process_group = unsafe { libc::getpgrp() };
        let identity =
            ProcessStartIdentity::capture(std::process::id() as i32, process_group).unwrap();
        assert!(identity.start_time.is_some());
        assert!(!identity.start_time_clock.is_empty());
    }
}

#[cfg(all(test, not(unix)))]
mod unsupported_tests {
    use super::*;

    #[test]
    fn unsupported_platform_keeps_admission_and_cleanup_disabled() {
        let primary = tempfile::tempdir().unwrap();
        let checkout = primary.path().join("checkout");
        fs::create_dir(&checkout).unwrap();

        assert!(matches!(
            begin_artifact_use(primary.path(), &checkout, 31, "test:31:unsupported").unwrap(),
            ArtifactUseAdmission::ProtocolUnavailable
        ));
        assert!(matches!(
            begin_artifact_use_scope(primary.path(), &checkout).unwrap(),
            ArtifactUseScopeAdmission::ProtocolUnavailable
        ));
        assert!(matches!(
            try_artifact_use_reclaimer(primary.path(), &checkout).unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable)
        ));
    }
}

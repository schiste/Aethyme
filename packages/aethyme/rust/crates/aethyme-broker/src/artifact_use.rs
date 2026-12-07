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

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[path = "artifact_use_inventory.rs"]
pub(crate) mod inventory;

const LEGACY_MARKER_SCHEMA_VERSION: u32 = 1;
const STABLE_MARKER_SCHEMA_VERSION: u32 = 2;
/// Names the inventory rule that lists a schema-1 marker whose only
/// difference from this checkout is its mount-scoped device numbers.
pub(crate) const LEGACY_MARKER_DEVICE_RENUMBER_RULE: &str = "legacy_marker_device_renumber";

/// What a user can do about markers listed through
/// [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`]. Reconciliation removes such a
/// marker only when a spawn or registry record saw its old device numbers;
/// one it retains for lack of that record is left to a manual decision.
pub(crate) fn legacy_marker_review_hint(session_id: i64) -> String {
    format!(
        "`aethyme broker gc artifact-use reconcile plan {session_id}` removes such a marker only \
         when a spawn or registry record saw its old device numbers; a marker it retains for \
         lack of that record stays until you confirm its producer process is gone and delete \
         the marker file under `.aethyme/run/artifact-use/` by hand"
    )
}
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

impl ProcessStartIdentity {
    /// Capture the process start token when the current platform exposes one.
    /// An absent token is recorded as unknown and must not be treated as proof
    /// that a later process with the same PID is the producer.
    pub(crate) fn capture(pid: i32, process_group: i32) -> io::Result<Self> {
        if pid <= 1 || process_group <= 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "invalid artifact producer process identity pid={pid} pgid={process_group}"
                ),
            ));
        }
        let (start_time, start_time_clock) =
            process_start_token(pid).unwrap_or((None, "unavailable"));
        Ok(Self {
            pid,
            process_group,
            start_time,
            start_time_clock: start_time_clock.to_owned(),
        })
    }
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

impl ArtifactUseLocations {
    fn resolve(primary_root: &Path, checkout_root: &Path) -> io::Result<Self> {
        let primary_root = primary_root.canonicalize()?;
        let checkout_root = checkout_root.canonicalize()?;
        let primary_identity = directory_identity(&primary_root)?;
        let primary_volume_uuid = capture_stable_volume_uuid(&primary_root, &primary_identity);
        let checkout_identity = directory_identity(&checkout_root)?;
        let checkout_volume_uuid = capture_stable_volume_uuid(&checkout_root, &checkout_identity);
        let checkout_key = checkout_key(&checkout_root)?;

        let run_dir = super::repository_runtime_directory(&primary_root)?;
        let runtime_dir = run_dir.join("artifact-use");
        super::ensure_real_directory(&runtime_dir)?;
        let canonical_runtime = runtime_dir.canonicalize()?;
        if canonical_runtime != runtime_dir || !canonical_runtime.starts_with(&run_dir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "artifact-use runtime directory is not a real directory under the primary repository: {}",
                    runtime_dir.display()
                ),
            ));
        }

        Ok(Self {
            primary_root,
            primary_identity,
            primary_volume_uuid,
            checkout_root,
            checkout_identity,
            checkout_volume_uuid,
            layout_lock_path: runtime_dir.join(format!("{checkout_key}.init.lock")),
            lock_path: runtime_dir.join(format!("{checkout_key}.lock")),
            marker_dir: runtime_dir.join(format!("{checkout_key}.markers")),
            checkout_key,
            runtime_dir,
        })
    }

    fn require_unchanged(&self) -> io::Result<()> {
        let current = Self::resolve(&self.primary_root, &self.checkout_root)?;
        if current != *self {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use primary or checkout root changed while its lock was acquired",
            ));
        }
        Ok(())
    }

    /// Initialize the persistent lock and marker layout under a short
    /// per-checkout exclusive lock. Marker storage is created and synced
    /// before the producer lock appears; a pre-existing producer lock with a
    /// missing marker directory is retained as unknown evidence.
    fn initialize_layout(&self, wait: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + wait;
        let mut removed_retries = 0_u32;
        let layout_lock = loop {
            let file = super::open_lock_file_nofollow(&self.layout_lock_path)?;
            if let Err(error) = super::verify_named_lock_file(&self.layout_lock_path, &file) {
                if layout_removed_underfoot(
                    &error,
                    &self.layout_lock_path,
                    &file,
                    &mut removed_retries,
                ) {
                    continue;
                }
                return Err(error);
            }
            match super::ExclusiveFileLock::try_acquire(file)? {
                Some(lock) => {
                    // A reconciler unlinks the init lock last, while it holds
                    // it. A waiter that wakes on that removed inode retries
                    // against the path rather than being refused.
                    match super::verify_named_lock_file(&self.layout_lock_path, &lock.file) {
                        Ok(()) => break lock,
                        Err(error)
                            if layout_removed_underfoot(
                                &error,
                                &self.layout_lock_path,
                                &lock.file,
                                &mut removed_retries,
                            ) =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                }
                None if Instant::now() >= deadline => return Ok(false),
                None => thread::sleep(
                    ARTIFACT_LAYOUT_LOCK_POLL
                        .min(deadline.saturating_duration_since(Instant::now())),
                ),
            }
        };
        self.require_unchanged()?;
        let lock_preexisted = path_exists(&self.lock_path)?;
        self.ensure_marker_dir_for_producer(lock_preexisted)?;
        let file = super::open_lock_file_nofollow(&self.lock_path)?;
        super::verify_named_lock_file(&self.lock_path, &file)?;
        self.sync_runtime_directory_chain()?;
        self.require_unchanged()?;
        drop(layout_lock);
        Ok(true)
    }

    /// Initialize the layout, then take the checkout lock shared without
    /// waiting. The lock file is opened without creating it: a layout removal
    /// between initialization and this open makes the open fail `NotFound`,
    /// and the layout is initialized again, so a producer never creates a lock
    /// with no marker directory beside it. A lock removed after it was opened
    /// fails the named-file check the same way and is retried.
    fn acquire_shared_checkout_lock(
        &self,
        layout_wait: Duration,
    ) -> io::Result<super::SharedFileLock> {
        for _ in 0..LAYOUT_REINITIALIZE_ATTEMPTS {
            if !self.initialize_layout(layout_wait)? {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use layout is being initialized; retry producer admission",
                ));
            }
            run_after_layout_initialized_hook();
            let file = match super::open_existing_lock_file_nofollow(&self.lock_path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let lock = super::SharedFileLock::try_acquire(file)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "checkout artifact use is reserved; retry producer admission",
                )
            })?;
            match super::verify_named_lock_file(&self.lock_path, &lock.file) {
                Ok(()) => return Ok(lock),
                Err(error) if lock_path_replaced(&self.lock_path, &lock.file, &error) => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "artifact-use layout was removed while admission opened it; retry producer admission",
        ))
    }

    /// Initialize the layout, then try the checkout lock exclusively without
    /// waiting. `None` means the layout is busy, the lock is held, or the
    /// layout was removed while this opened it: the caller reports contention
    /// and tries again later. Opens the lock without creating it, for the
    /// reason given on [`Self::acquire_shared_checkout_lock`].
    fn try_exclusive_checkout_lock(&self) -> io::Result<Option<super::ExclusiveFileLock>> {
        if !self.initialize_layout(Duration::ZERO)? {
            return Ok(None);
        }
        run_after_layout_initialized_hook();
        let file = match super::open_existing_lock_file_nofollow(&self.lock_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(lock) = super::ExclusiveFileLock::try_acquire(file)? else {
            return Ok(None);
        };
        match super::verify_named_lock_file(&self.lock_path, &lock.file) {
            Ok(()) => Ok(Some(lock)),
            Err(error) if lock_path_replaced(&self.lock_path, &lock.file, &error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Persist the complete runtime-directory path and its entries before a
    /// producer marker can authorize any managed writes.
    fn sync_runtime_directory_chain(&self) -> io::Result<()> {
        let state_dir = self.primary_root.join(".aethyme");
        let run_dir = state_dir.join("run");
        sync_directory(&self.runtime_dir)?;
        sync_directory(&run_dir)?;
        sync_directory(&state_dir)?;
        sync_directory(&self.primary_root)
    }

    fn ensure_marker_dir(&self) -> io::Result<()> {
        super::ensure_real_directory(&self.marker_dir)?;
        let canonical = self.marker_dir.canonicalize()?;
        if canonical != self.marker_dir || !canonical.starts_with(&self.runtime_dir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "artifact-use marker directory is not a real child of the runtime directory: {}",
                    self.marker_dir.display()
                ),
            ));
        }
        Ok(())
    }

    fn ensure_marker_dir_for_producer(&self, lock_preexisted: bool) -> io::Result<()> {
        match fs::symlink_metadata(&self.marker_dir) {
            Ok(metadata) if metadata.file_type().is_dir() => self.ensure_marker_dir(),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use marker path is not a real directory",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !lock_preexisted => {
                self.ensure_marker_dir()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker directory is missing for an existing lock; retain the checkout",
            )),
            Err(error) => Err(error),
        }
    }

    fn marker_for(&self, marker: &ArtifactUseMarker) -> io::Result<()> {
        if let Some(reason) = marker_identity_mismatch(self, marker, LegacyDevicePolicy::Exact) {
            return Err(invalid_marker(reason));
        }
        Ok(())
    }

    /// Validate one marker found by a collector's inventory. Returns true
    /// when a schema-1 marker matched this checkout through rule
    /// [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`]: every path, inode, key and
    /// schema check holds, and only its saved device numbers differ from
    /// today's mount. Such a marker still blocks the collector.
    fn inventory_marker_for(&self, marker: &ArtifactUseMarker) -> io::Result<bool> {
        if let Some(reason) = marker_identity_mismatch(self, marker, LegacyDevicePolicy::Inventory)
        {
            return Err(invalid_marker(reason));
        }
        Ok(marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
            && (marker.primary_device != self.primary_identity.device
                || marker.checkout_device != self.checkout_identity.device))
    }

    fn new_marker_volume_evidence(&self) -> (u32, Option<[u8; 16]>, Option<[u8; 16]>) {
        match (self.primary_volume_uuid, self.checkout_volume_uuid) {
            (Some(primary), Some(checkout))
                if stable_volume_uuid_is_nonzero(&primary)
                    && stable_volume_uuid_is_nonzero(&checkout) =>
            {
                (STABLE_MARKER_SCHEMA_VERSION, Some(primary), Some(checkout))
            }
            _ => (LEGACY_MARKER_SCHEMA_VERSION, None, None),
        }
    }
}

// Test seam: runs once at the point a producer or reclaimer has finished
// initializing the layout and not yet opened the checkout lock, so a test can
// remove the layout in exactly that window.
#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_LAYOUT_INITIALIZED: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_after_layout_initialized_hook() {
    AFTER_LAYOUT_INITIALIZED.with(|hook| {
        if let Some(run) = hook.borrow_mut().as_mut() {
            run();
        }
    });
}

#[cfg(not(test))]
fn run_after_layout_initialized_hook() {}

/// Whether a verification failure means the layout file was removed (or
/// replaced) after it was opened, which a reconciler does under both locks.
/// Bounded so a symlink or hard link planted at the path still ends in the
/// original refusal.
fn layout_removed_underfoot(
    error: &io::Error,
    path: &Path,
    opened: &File,
    retries: &mut u32,
) -> bool {
    if *retries >= LAYOUT_REINITIALIZE_ATTEMPTS * 2 || !lock_path_replaced(path, opened, error) {
        return false;
    }
    *retries += 1;
    true
}

/// Whether `error`, from `verify_named_lock_file(path, opened)`, means the
/// lock file was replaced after it was opened, which is what a reconciler
/// does under both locks: the path is now missing, or names another inode
/// that is an ordinary single-link file. `InvalidInput` also reports a
/// hard-linked or non-regular lock, which is a persistent fault and not a
/// race: that stays a refusal.
fn lock_path_replaced(path: &Path, opened: &File, error: &io::Error) -> bool {
    match error.kind() {
        io::ErrorKind::NotFound => true,
        io::ErrorKind::InvalidInput => {
            let named = match fs::symlink_metadata(path) {
                Ok(named) => named,
                Err(error) => return error.kind() == io::ErrorKind::NotFound,
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let Ok(opened) = opened.metadata() else {
                    return false;
                };
                named.file_type().is_file()
                    && named.nlink() == 1
                    && (named.dev(), named.ino()) != (opened.dev(), opened.ino())
            }
            #[cfg(not(unix))]
            {
                drop((named, opened));
                false
            }
        }
        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn capture_stable_volume_uuid(path: &Path, identity: &DirectoryIdentity) -> Option<[u8; 16]> {
    let uuid = crate::worktree_registry::stable_volume_uuid_for_object(
        path,
        identity.device,
        identity.inode,
    )
    .ok()?;
    stable_volume_uuid_is_nonzero(&uuid).then_some(uuid)
}

#[cfg(not(target_os = "macos"))]
fn capture_stable_volume_uuid(_path: &Path, _identity: &DirectoryIdentity) -> Option<[u8; 16]> {
    None
}

fn stable_volume_uuid_is_nonzero(uuid: &[u8; 16]) -> bool {
    uuid.iter().any(|byte| *byte != 0)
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

fn marker_identity_mismatch(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    legacy_devices: LegacyDevicePolicy,
) -> Option<&'static str> {
    marker_identity_mismatch_for(locations, marker, legacy_devices, CheckoutObject::Live)
}

fn marker_identity_mismatch_for(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    legacy_devices: LegacyDevicePolicy,
    checkout_object: CheckoutObject,
) -> Option<&'static str> {
    let schema_mismatch = match marker.schema_version {
        LEGACY_MARKER_SCHEMA_VERSION
            if marker.primary_volume_uuid.is_none() && marker.checkout_volume_uuid.is_none() =>
        {
            None
        }
        LEGACY_MARKER_SCHEMA_VERSION => {
            Some("artifact-use marker schema 1 must not contain stable volume UUIDs")
        }
        STABLE_MARKER_SCHEMA_VERSION => {
            match (marker.primary_volume_uuid, marker.checkout_volume_uuid) {
                (Some(primary), Some(checkout))
                    if stable_volume_uuid_is_nonzero(&primary)
                        && stable_volume_uuid_is_nonzero(&checkout) =>
                {
                    None
                }
                _ => Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs"),
            }
        }
        _ => Some("artifact-use marker schema version is unsupported"),
    };
    if let Some(reason) = schema_mismatch {
        return Some(reason);
    }

    let Some(primary_root) = locations.primary_root.to_str() else {
        return Some("artifact-use primary root path is not representable as UTF-8");
    };
    if marker.primary_root != primary_root {
        return Some("artifact-use marker primary root path does not match");
    }
    if marker.primary_inode != locations.primary_identity.inode {
        return Some("artifact-use marker primary root inode does not match");
    }
    let Some(checkout_root) = locations.checkout_root.to_str() else {
        return Some("artifact-use checkout root path is not representable as UTF-8");
    };
    if marker.checkout_root != checkout_root {
        return Some("artifact-use marker checkout root path does not match");
    }
    let (expected_checkout_inode, retired_checkout_device) = match checkout_object {
        CheckoutObject::Live => (locations.checkout_identity.inode, None),
        CheckoutObject::Retired { device, inode } => (inode, Some(device)),
    };
    if marker.checkout_inode != expected_checkout_inode {
        return Some("artifact-use marker checkout root inode does not match");
    }
    // The witness and the marker both saved the retired object's device
    // number while it existed, so they must agree exactly.
    if retired_checkout_device.is_some_and(|device| marker.checkout_device != device) {
        return Some("artifact-use marker checkout root device does not match its retired witness");
    }
    if marker.checkout_key != locations.checkout_key {
        return Some("artifact-use marker checkout key does not match");
    }

    match marker.schema_version {
        LEGACY_MARKER_SCHEMA_VERSION => {
            let (check_primary, check_checkout) = match legacy_devices {
                LegacyDevicePolicy::Exact => (true, true),
                LegacyDevicePolicy::Review {
                    checkout_device_witnessed,
                } => (false, !checkout_device_witnessed),
                LegacyDevicePolicy::Inventory => (false, false),
            };
            if check_primary && marker.primary_device != locations.primary_identity.device {
                return Some("artifact-use marker primary root device does not match");
            }
            if check_checkout
                && retired_checkout_device.is_none()
                && marker.checkout_device != locations.checkout_identity.device
            {
                return Some("artifact-use marker checkout root device does not match");
            }
        }
        STABLE_MARKER_SCHEMA_VERSION => {
            if marker.primary_volume_uuid != locations.primary_volume_uuid {
                return Some("artifact-use marker primary stable volume UUID does not match");
            }
            if marker.checkout_volume_uuid != locations.checkout_volume_uuid {
                return Some("artifact-use marker checkout stable volume UUID does not match");
            }
        }
        _ => return Some("artifact-use marker schema version is unsupported"),
    }

    if marker.nonce.is_empty() {
        return Some("artifact-use marker nonce is empty");
    }
    if marker.session_id < 0 {
        return Some("artifact-use marker session ID is invalid");
    }
    if marker.invocation_id.is_empty() {
        return Some("artifact-use marker invocation ID is empty");
    }
    None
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

impl ArtifactUseProducer {
    pub(crate) fn is_pre_dispatch(&self) -> bool {
        !self.marker_removed
            && self.marker.phase == ArtifactUsePhase::PreDispatch
            && self.marker.process.is_none()
    }

    pub(crate) fn is_unsettled_running(&self) -> bool {
        !self.marker_removed && self.marker.phase == ArtifactUsePhase::Running
    }

    /// Bind this invocation to the owned child and assigned group immediately
    /// before the supervisor dispatches its command. For inline execution,
    /// the child is the helper whose assigned group the command inherits; a
    /// gate uses the command child directly. If the start token cannot be
    /// read, the durable marker remains unknown to reconciliation after
    /// supervisor death.
    pub(crate) fn mark_process_started(
        &mut self,
        child: &std::process::Child,
        process_group: i32,
    ) -> io::Result<()> {
        if self.marker_removed
            || self.marker.phase != ArtifactUsePhase::PreDispatch
            || self.marker.process.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use producer already dispatched or its marker was settled",
            ));
        }
        self.marker.phase = ArtifactUsePhase::Running;
        self.marker.process = None;
        let pid = match i32::try_from(child.id()) {
            Ok(pid) if pid > 1 && process_group > 1 => pid,
            _ => {
                self.persist_marker()?;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "artifact producer child or process group has an invalid identity",
                ));
            }
        };
        #[cfg(test)]
        if FAIL_IDENTITY_CAPTURE.with(std::cell::Cell::get) {
            return Err(io::Error::other(
                "injected process start identity capture failure",
            ));
        }
        self.marker.process = Some(ProcessStartIdentity::capture(pid, process_group)?);
        self.persist_marker()
    }

    /// Whether this producer holds a process identity for its marker: the
    /// identity capture after dispatch succeeded.
    pub(crate) fn has_process_identity(&self) -> bool {
        self.marker.process.is_some()
    }

    /// Clear the marker of a child whose dispatch happened but whose process
    /// identity could not be captured, after the caller killed and reaped it.
    ///
    /// Without an identity the marker file stays `pre_dispatch`, which no
    /// reconciler may remove on the lock alone, so a failed capture used to
    /// leak it. Here the caller proves the child is gone itself: it owns the
    /// child, so a reaped child cannot be recycled into another process, and
    /// its process group (the group the gate created for it, whose id is the
    /// child's PID) must be confirmed absent. Refuses unless both hold;
    /// anything else keeps the marker.
    pub(crate) fn finish_reaped_without_identity(
        &mut self,
        child: &mut std::process::Child,
    ) -> io::Result<()> {
        if self.marker_removed || self.marker.process.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker is settled or already has a process identity",
            ));
        }
        if child.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "artifact-use command child is not reaped",
            ));
        }
        #[cfg(unix)]
        {
            let group = i32::try_from(child.id()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "supervised child PID cannot be represented as a process group",
                )
            })?;
            if group <= 1 || !crate::gates::gate_process_group_absent(group) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use process group is present or could not be confirmed absent",
                ));
            }
            self.remove_marker()?;
            crate::phase_telemetry::add(
                "artifact_use_marker_cleared_after_capture_failure",
                Duration::ZERO,
            );
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use process settlement is unavailable on this platform",
            ))
        }
    }

    /// Clear a marker only when dispatch is known not to have occurred.
    pub(crate) fn finish_not_started(&mut self) -> io::Result<()> {
        if self.marker.phase != ArtifactUsePhase::PreDispatch || self.marker.process.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cannot clear an artifact-use marker after command dispatch",
            ));
        }
        self.remove_marker()
    }

    /// Clear a running marker only after this owned child has exited and its
    /// recorded process group is observed absent. The group observation is
    /// performed here so callers cannot clear with a boolean attestation.
    pub(crate) fn finish_verified_quiescence(
        &mut self,
        child: &mut std::process::Child,
    ) -> io::Result<()> {
        if self.marker.phase != ArtifactUsePhase::Running || self.marker_removed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker is not an unsettled running producer",
            ));
        }
        let process = self.marker.process.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker has no process identity; retain it as unknown",
            )
        })?;
        let child_pid = i32::try_from(child.id()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "supervised child PID cannot be represented in the artifact-use marker",
            )
        })?;
        if child_pid != process.pid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use marker PID does not match the owned child",
            ));
        }
        if child.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "artifact-use command child is still running",
            ));
        }
        #[cfg(unix)]
        {
            if !crate::gates::gate_process_group_absent(process.process_group) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use process group is present or could not be confirmed absent",
                ));
            }
            self.remove_marker()
        }
        #[cfg(not(unix))]
        {
            let _ = process.process_group;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use process settlement is unavailable on this platform",
            ))
        }
    }

    fn persist_marker(&mut self) -> io::Result<()> {
        self.locations.require_unchanged()?;
        super::verify_named_lock_file(&self.marker_path, &self.marker_file)?;
        let bytes = serde_json::to_vec(&self.marker)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if bytes.len() as u64 > MAX_MARKER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker exceeds its bounded record size",
            ));
        }
        self.marker_file.set_len(0)?;
        self.marker_file.seek(SeekFrom::Start(0))?;
        self.marker_file.write_all(&bytes)?;
        self.marker_file.sync_all()?;
        sync_directory(&self.locations.marker_dir)
    }

    fn remove_marker(&mut self) -> io::Result<()> {
        if self.marker_removed {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "artifact-use marker was already removed",
            ));
        }
        self.locations.require_unchanged()?;
        super::verify_named_lock_file(&self.marker_path, &self.marker_file)?;
        fs::remove_file(&self.marker_path)?;
        self.marker_removed = true;
        sync_directory(&self.locations.marker_dir)
    }
}

/// An exclusive reservation returned only when the full durable marker
/// inventory was readable and empty. It is a synchronization primitive, not
/// cleanup authority.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct ArtifactUseReclaimer {
    _lock: super::ExclusiveFileLock,
}

/// Begin a protocol-aware producer lifetime for one canonical checkout.
/// Session IDs are evidence in the marker, not part of the lock key: distinct
/// broker sessions that name the same checkout contend on the same inode.
///
/// On non-Unix targets, `ProtocolUnavailable` is a permanent target-level
/// lane: callers may continue ordinary work only while every reclaimer remains
/// blocked. On Unix, an error means admission failed and the caller must not
/// dispatch the managed command.
pub(crate) fn begin_artifact_use(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
) -> io::Result<ArtifactUseAdmission> {
    begin_artifact_use_with_layout_wait(
        primary_root,
        checkout_root,
        session_id,
        invocation_id,
        ARTIFACT_LAYOUT_LOCK_WAIT,
    )
}

/// Begin a producer without waiting for another process to initialize the
/// marker layout. Gate admission calls this while holding the brief lifecycle
/// claim, so contention must refuse before dispatch instead of holding that
/// claim while polling.
pub(crate) fn begin_artifact_use_nonblocking(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
) -> io::Result<ArtifactUseAdmission> {
    begin_artifact_use_with_layout_wait(
        primary_root,
        checkout_root,
        session_id,
        invocation_id,
        Duration::ZERO,
    )
}

fn begin_artifact_use_with_layout_wait(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
    layout_wait: Duration,
) -> io::Result<ArtifactUseAdmission> {
    if session_id < 0 || invocation_id.is_empty() || invocation_id.len() > 256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "artifact-use admission requires a nonnegative session ID and a bounded invocation ID",
        ));
    }
    if !cfg!(unix) {
        return Ok(ArtifactUseAdmission::ProtocolUnavailable);
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let lock = locations.acquire_shared_checkout_lock(layout_wait)?;
    locations.require_unchanged()?;

    let nonce = next_nonce();
    let marker_path = locations.marker_dir.join(format!("{nonce}.json"));
    let (schema_version, primary_volume_uuid, checkout_volume_uuid) =
        locations.new_marker_volume_evidence();
    let marker = ArtifactUseMarker {
        schema_version,
        nonce,
        primary_root: path_text(&locations.primary_root)?,
        primary_device: locations.primary_identity.device,
        primary_inode: locations.primary_identity.inode,
        primary_volume_uuid,
        checkout_root: path_text(&locations.checkout_root)?,
        checkout_device: locations.checkout_identity.device,
        checkout_inode: locations.checkout_identity.inode,
        checkout_volume_uuid,
        checkout_key: locations.checkout_key.clone(),
        session_id,
        invocation_id: invocation_id.to_owned(),
        phase: ArtifactUsePhase::PreDispatch,
        process: None,
    };
    locations.marker_for(&marker)?;
    let marker_file = create_marker_file(&marker_path)?;
    if let Err(error) = write_new_marker(&marker_path, &marker_file, &marker, &locations.marker_dir)
    {
        // No command has been dispatched yet, so removal is safe. If cleanup
        // or its directory sync fails, the remaining marker is conservatively
        // retained for future reconciliation.
        let cleanup = remove_new_marker(&marker_path, &marker_file, &locations.marker_dir);
        return match cleanup {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(io::Error::new(
                error.kind(),
                format!("{error}; pre-dispatch marker cleanup also failed: {cleanup_error}"),
            )),
        };
    }
    if let Err(error) = locations.require_unchanged() {
        let cleanup = remove_new_marker(&marker_path, &marker_file, &locations.marker_dir);
        return match cleanup {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(io::Error::new(
                error.kind(),
                format!("{error}; pre-dispatch marker cleanup also failed: {cleanup_error}"),
            )),
        };
    }
    Ok(ArtifactUseAdmission::Admitted(Box::new(
        ArtifactUseProducer {
            _lock: lock,
            marker_file,
            marker_path,
            marker,
            marker_removed: false,
            locations,
        },
    )))
}

/// Build a unique bounded identifier for one caller invocation. Session zero
/// represents a gate run without a broker session; it does not affect the
/// canonical-checkout lock key.
pub(crate) fn invocation_id(kind: &str, session_id: i64) -> String {
    format!("{kind}:{session_id}:{}", next_nonce())
}

/// Reserve a canonical checkout while the current broker process performs
/// synchronous managed work. Any dispatched child must use
/// `begin_artifact_use` separately so its durable marker survives broker
/// process death. The nonblocking shared-lock attempt keeps foreground work
/// bounded when a future reclaimer is active.
pub(crate) fn begin_artifact_use_scope(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseScopeAdmission> {
    if !cfg!(unix) {
        return Ok(ArtifactUseScopeAdmission::ProtocolUnavailable);
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let lock = locations.acquire_shared_checkout_lock(ARTIFACT_LAYOUT_LOCK_WAIT)?;
    locations.require_unchanged()?;
    Ok(ArtifactUseScopeAdmission::Admitted(ArtifactUseScope {
        _lock: lock,
    }))
}

/// Like [`try_artifact_use_reclaimer`], for the idle strip of an open
/// session: a marker whose producer is proved gone does not block. The proof
/// is the reconcile lane's: a `running` marker with a recorded process
/// identity, whose PID and start token are absent or reused, and whose
/// process group is absent (checked twice). Any other marker blocks as
/// before. Markers are never removed here. Returns the attempt and how many
/// markers were passed this way.
pub(crate) fn try_artifact_use_reclaimer_past_exited_producers(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<(ArtifactUseReclaimTry, usize)> {
    let (attempt, passed, _) = reclaim_past_exited_producers(primary_root, checkout_root, None)?;
    Ok((attempt, passed))
}

/// Like [`try_artifact_use_reclaimer_past_exited_producers`], and also past a
/// `pre_dispatch` marker with no process identity whose file has not changed
/// for `quiet_for`.
///
/// What proves it safe is the exclusive lock (no live producer holds the
/// shared one) together with the caller's own process-use and open-file check
/// under its claim; the marker itself proves nothing. A `pre_dispatch` marker
/// can outlive a child that ran: (a) the broker is SIGKILLed between the
/// spawn and persisting `running`, leaving an orphan child (the process-use
/// check covers it; the quiet window only makes a live orphan unlikely), and
/// (b) `ProcessStartIdentity::capture` fails, so the file stays `pre_dispatch`
/// after a real dispatch. The gate now kills and reaps such a child itself and
/// clears the marker (`finish_reaped_without_identity`); (b) remains the
/// source of markers leaked before that, and of any a supervisor death leaves. The mtime is a
/// heuristic: a forward clock jump, or a restore that keeps mtimes, can pass a
/// marker early, and only the process-use check backs that up. A younger
/// marker still blocks. Markers are never removed here. Returns the attempt,
/// the markers passed as exited producers and the `pre_dispatch` markers
/// passed.
pub(crate) fn try_artifact_use_reclaimer_past_leaked_producers(
    primary_root: &Path,
    checkout_root: &Path,
    quiet_for: Duration,
) -> io::Result<(ArtifactUseReclaimTry, usize, usize)> {
    reclaim_past_exited_producers(primary_root, checkout_root, Some(quiet_for))
}

fn reclaim_past_exited_producers(
    primary_root: &Path,
    checkout_root: &Path,
    quiet_pre_dispatch_for: Option<Duration>,
) -> io::Result<(ArtifactUseReclaimTry, usize, usize)> {
    if !cfg!(unix) {
        return Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable),
            0,
            0,
        ));
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let Some(lock) = locations.try_exclusive_checkout_lock()? else {
        return Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended),
            0,
            0,
        ));
    };
    locations.require_unchanged()?;
    let (markers, legacy_device_renumbered) = read_marker_inventory(&locations)?;
    locations.require_unchanged()?;
    let mut passed_exited = 0_usize;
    let mut passed_pre_dispatch = 0_usize;
    let mut live: Vec<ArtifactUseMarker> = Vec::new();
    for marker in markers {
        if producer_proved_exited(&marker) {
            passed_exited += 1;
        } else if quiet_pre_dispatch_for
            .is_some_and(|quiet| leaked_pre_dispatch_marker(&locations, &marker, quiet))
        {
            passed_pre_dispatch += 1;
        } else {
            live.push(marker);
        }
    }
    if live.is_empty() {
        Ok((
            ArtifactUseReclaimTry::Acquired(ArtifactUseReclaimer { _lock: lock }),
            passed_exited,
            passed_pre_dispatch,
        ))
    } else {
        Ok((
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                markers: live,
                legacy_device_renumbered,
            }),
            passed_exited,
            passed_pre_dispatch,
        ))
    }
}

/// Whether `marker` is a `pre_dispatch` marker with no process identity whose
/// file has not been modified for `quiet`. An unreadable or future mtime is
/// not old: the marker blocks.
fn leaked_pre_dispatch_marker(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    quiet: Duration,
) -> bool {
    if marker.phase != ArtifactUsePhase::PreDispatch || marker.process.is_some() {
        return false;
    }
    let path = locations.marker_dir.join(format!("{}.json", marker.nonce));
    fs::symlink_metadata(&path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age >= quiet)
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

/// Whether `marker`'s producer is proved gone (see
/// [`try_artifact_use_reclaimer_past_exited_producers`]).
fn producer_proved_exited(marker: &ArtifactUseMarker) -> bool {
    if marker.phase != ArtifactUsePhase::Running {
        return false;
    }
    let Some(process) = marker.process.as_ref() else {
        return false;
    };
    if validate_reconciliation_process_identity(process).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        if !matches!(
            observe_process_identity(process),
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        ) {
            return false;
        }
        let group_absent = crate::gates::gate_process_group_absent(process.process_group);
        process_and_group_proof_allows_removal(observe_process_identity(process), group_absent)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Read-only plan for explicit reconciliation of one closed checkout cohort.
/// The normal reclaimer remains strict and continues to block on every marker.
pub(crate) fn plan_artifact_use_marker_reconciliation(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
) -> io::Result<ArtifactUseReconcilePlan> {
    let claim = ArtifactUseReconcileClaim::acquire(primary_root, checkout_root)?;
    let (plan, _) = claim.plan(selected_session_id, cohort, registry)?;
    Ok(plan)
}

/// Apply one explicit plan only after rebuilding its complete digest under the
/// lifecycle, registry, layout, and checkout claims. Each candidate is
/// re-read and its PID/start token and group absence are rechecked immediately
/// before unlink. Later evidence or sync failures return typed per-marker
/// progress; no process is signalled and no checkout is removed.
pub(crate) fn apply_artifact_use_marker_reconciliation(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    confirmed_digest: &str,
) -> io::Result<ArtifactUseReconcileReport> {
    apply_artifact_use_marker_reconciliation_impl(
        primary_root,
        checkout_root,
        selected_session_id,
        cohort,
        registry,
        confirmed_digest,
        |_, _| {},
    )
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

fn apply_artifact_use_marker_reconciliation_impl<F>(
    primary_root: &Path,
    checkout_root: &Path,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    confirmed_digest: &str,
    mut after_unlink: F,
) -> io::Result<ArtifactUseReconcileReport>
where
    F: FnMut(&Path, &str),
{
    let claim = ArtifactUseReconcileClaim::acquire(primary_root, checkout_root)?;
    let (plan, records) = claim.plan(selected_session_id, cohort, registry)?;
    if plan.digest != confirmed_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "artifact-use reconciliation plan changed; review digest {} before applying",
                plan.digest
            ),
        ));
    }

    let mut expected_remaining = records;
    let mut outcomes = plan
        .markers
        .iter()
        .map(initial_reconcile_outcome)
        .collect::<Vec<_>>();
    for (planned_index, planned) in plan.markers.iter().enumerate() {
        if !matches!(
            &planned.disposition,
            ArtifactUseReconcileDisposition::RemoveIfConfirmed
        ) {
            continue;
        }
        match attempt_reconcile_marker_removal(
            &claim,
            selected_session_id,
            cohort,
            registry,
            &expected_remaining,
            &planned.filename,
            &mut after_unlink,
        ) {
            Ok(()) => {
                if let Some(index) = expected_remaining
                    .iter()
                    .position(|record| record.filename == planned.filename)
                {
                    expected_remaining.remove(index);
                }
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome: ArtifactUseReconcileOutcomeKind::Removed {
                        directory_sync: ArtifactUseReconcileDirectorySync::Synced,
                    },
                });
            }
            Err(ArtifactUseReconcileAttemptError::MarkerDirectorySyncFailed(reason)) => {
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome: ArtifactUseReconcileOutcomeKind::Removed {
                        directory_sync: ArtifactUseReconcileDirectorySync::Unconfirmed,
                    },
                });
                mark_remaining_candidates_unknown(
                    &plan.markers,
                    &mut outcomes,
                    planned_index + 1,
                    "apply stopped after a marker-directory sync failure",
                );
                return Ok(ArtifactUseReconcileReport {
                    plan_digest: plan.digest,
                    outcomes: finish_reconcile_outcomes(outcomes),
                    stopped: Some(ArtifactUseReconcileApplyStop {
                        kind: ArtifactUseReconcileApplyStopKind::MarkerDirectorySyncFailed,
                        marker_filename: planned.filename.clone(),
                        reason,
                    }),
                });
            }
            Err(error) => {
                let (kind, outcome, reason) = error.into_stop_and_outcome();
                outcomes[planned_index] = Some(ArtifactUseReconcileMarkerOutcome {
                    filename: planned.filename.clone(),
                    bytes_sha256: planned.bytes_sha256.clone(),
                    outcome,
                });
                mark_remaining_candidates_unknown(
                    &plan.markers,
                    &mut outcomes,
                    planned_index + 1,
                    "apply stopped before this candidate was re-proven",
                );
                return Ok(ArtifactUseReconcileReport {
                    plan_digest: plan.digest,
                    outcomes: finish_reconcile_outcomes(outcomes),
                    stopped: Some(ArtifactUseReconcileApplyStop {
                        kind,
                        marker_filename: planned.filename.clone(),
                        reason,
                    }),
                });
            }
        }
    }

    Ok(ArtifactUseReconcileReport {
        plan_digest: plan.digest,
        outcomes: finish_reconcile_outcomes(outcomes),
        stopped: None,
    })
}

fn initial_reconcile_outcome(
    marker: &ArtifactUseReconcileMarker,
) -> Option<ArtifactUseReconcileMarkerOutcome> {
    let outcome = match &marker.disposition {
        ArtifactUseReconcileDisposition::RemoveIfConfirmed => return None,
        ArtifactUseReconcileDisposition::Retain { reason } => {
            ArtifactUseReconcileOutcomeKind::Retained {
                reason: reason.clone(),
            }
        }
        ArtifactUseReconcileDisposition::Unknown { reason } => {
            ArtifactUseReconcileOutcomeKind::Unknown {
                reason: reason.clone(),
            }
        }
    };
    Some(ArtifactUseReconcileMarkerOutcome {
        filename: marker.filename.clone(),
        bytes_sha256: marker.bytes_sha256.clone(),
        outcome,
    })
}

fn finish_reconcile_outcomes(
    outcomes: Vec<Option<ArtifactUseReconcileMarkerOutcome>>,
) -> Vec<ArtifactUseReconcileMarkerOutcome> {
    outcomes
        .into_iter()
        .map(|outcome| outcome.expect("every planned marker receives an apply outcome"))
        .collect()
}

fn mark_remaining_candidates_unknown(
    markers: &[ArtifactUseReconcileMarker],
    outcomes: &mut [Option<ArtifactUseReconcileMarkerOutcome>],
    start: usize,
    reason: &str,
) {
    for (marker, outcome) in markers.iter().zip(outcomes).skip(start) {
        if outcome.is_none() {
            *outcome = Some(ArtifactUseReconcileMarkerOutcome {
                filename: marker.filename.clone(),
                bytes_sha256: marker.bytes_sha256.clone(),
                outcome: ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.to_owned(),
                },
            });
        }
    }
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

impl ArtifactUseReconcileAttemptError {
    fn into_stop_and_outcome(
        self,
    ) -> (
        ArtifactUseReconcileApplyStopKind,
        ArtifactUseReconcileOutcomeKind,
        String,
    ) {
        match self {
            Self::InventoryChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::InventoryChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::ProducerStillActive(reason) => (
                ArtifactUseReconcileApplyStopKind::ProducerStillActive,
                ArtifactUseReconcileOutcomeKind::Retained {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::ProcessProofUnknown(reason) => (
                ArtifactUseReconcileApplyStopKind::ProcessProofUnknown,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::RegistryChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::RegistryChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::LayoutChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::LayoutChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerRemovalFailed(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerRemovalFailed,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerDirectorySyncFailed(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerDirectorySyncFailed,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
        }
    }
}

fn attempt_reconcile_marker_removal<F>(
    claim: &ArtifactUseReconcileClaim,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    expected_remaining: &[ReconcileMarkerRecord],
    filename: &str,
    after_unlink: &mut F,
) -> Result<(), ArtifactUseReconcileAttemptError>
where
    F: FnMut(&Path, &str),
{
    claim
        .verify_inventory(expected_remaining)
        .map_err(|error| ArtifactUseReconcileAttemptError::InventoryChanged(error.to_string()))?;
    let record = expected_remaining
        .iter()
        .find(|record| record.filename == filename)
        .ok_or_else(|| {
            ArtifactUseReconcileAttemptError::InventoryChanged(
                "planned marker disappeared before removal".into(),
            )
        })?;
    let (current, mut current_file) =
        read_reconcile_marker_file_with_handle(&claim.locations.marker_dir, filename)
            .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if &current != record {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker bytes or file identity changed before removal".into(),
        ));
    }
    match reconciliation_disposition(
        &claim.locations,
        selected_session_id,
        cohort,
        registry,
        &current,
    ) {
        ArtifactUseReconcileDisposition::RemoveIfConfirmed => {}
        ArtifactUseReconcileDisposition::Retain { reason } => {
            return Err(ArtifactUseReconcileAttemptError::ProducerStillActive(
                reason,
            ));
        }
        ArtifactUseReconcileDisposition::Unknown { reason } => {
            return Err(ArtifactUseReconcileAttemptError::ProcessProofUnknown(
                reason,
            ));
        }
    }
    registry
        .revalidate()
        .map_err(|error| ArtifactUseReconcileAttemptError::RegistryChanged(error.to_string()))?;
    claim
        .locations
        .require_existing_unchanged()
        .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    super::verify_named_lock_file(&claim.locations.lock_path, &claim.checkout_lock_file)
        .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    super::verify_named_lock_file(&claim.locations.layout_lock_path, &claim.layout_lock_file)
        .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    let marker_path = claim.locations.marker_dir.join(filename);
    let before_recheck = current_file
        .metadata()
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if metadata_identity(&before_recheck)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?
        != current.file_identity
    {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker file identity changed before removal".into(),
        ));
    }
    current_file
        .seek(SeekFrom::Start(0))
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    let mut rechecked_bytes = Vec::new();
    (&mut current_file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut rechecked_bytes)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    super::verify_named_lock_file(&marker_path, &current_file)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if rechecked_bytes != record.bytes
        || metadata_identity(
            &current_file.metadata().map_err(|error| {
                ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string())
            })?,
        )
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?
            != current.file_identity
    {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker bytes changed immediately before removal".into(),
        ));
    }
    fs::remove_file(&marker_path).map_err(|error| {
        ArtifactUseReconcileAttemptError::MarkerRemovalFailed(error.to_string())
    })?;
    after_unlink(&claim.locations.marker_dir, filename);
    sync_directory(&claim.locations.marker_dir).map_err(|error| {
        ArtifactUseReconcileAttemptError::MarkerDirectorySyncFailed(error.to_string())
    })?;
    Ok(())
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

impl ArtifactUseReconcileClaim {
    fn acquire(primary_root: &Path, checkout_root: &Path) -> io::Result<Self> {
        if !cfg!(unix) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use marker reconciliation is unavailable on this platform",
            ));
        }
        let locations = resolve_existing_locations(primary_root, checkout_root)?;
        let layout_lock_file = open_existing_lock_readwrite(&locations.layout_lock_path)?;
        let layout_lock =
            super::ExclusiveFileLock::try_acquire(layout_lock_file)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "artifact-use layout is busy")
            })?;
        super::verify_named_lock_file(&locations.layout_lock_path, &layout_lock.file)?;
        locations.require_existing_unchanged()?;

        let checkout_lock_file = open_existing_lock_readwrite(&locations.lock_path)?;
        let checkout_lock =
            super::ExclusiveFileLock::try_acquire(checkout_lock_file)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "artifact-use checkout is busy")
            })?;
        super::verify_named_lock_file(&locations.lock_path, &checkout_lock.file)?;
        locations.require_existing_unchanged()?;

        let (marker_directory_identity, _) = read_reconcile_marker_inventory(&locations)?;
        Ok(Self {
            locations,
            marker_directory_identity,
            layout_lock_file: layout_lock.file.try_clone()?,
            checkout_lock_file: checkout_lock.file.try_clone()?,
            _layout_lock: layout_lock,
            _checkout_lock: checkout_lock,
        })
    }

    fn plan(
        &self,
        selected_session_id: i64,
        cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
        registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    ) -> io::Result<(ArtifactUseReconcilePlan, Vec<ReconcileMarkerRecord>)> {
        self.locations.require_existing_unchanged()?;
        if cohort.worktree() != self.locations.checkout_root.as_path()
            || !cohort.session_ids().contains(&selected_session_id)
        {
            return Err(invalid_marker(
                "selected session is not in the exact closed checkout cohort",
            ));
        }
        if !registry.matches_marker_identity(
            &self.locations.primary_root,
            self.locations.primary_identity.device,
            self.locations.primary_identity.inode,
        ) {
            return Err(invalid_marker(
                "validated root registry witness does not bind the current primary root",
            ));
        }
        registry.revalidate()?;
        let (marker_directory_identity, records) =
            read_reconcile_marker_inventory(&self.locations)?;
        if marker_directory_identity != self.marker_directory_identity {
            return Err(invalid_marker(
                "artifact-use marker directory changed during reconciliation",
            ));
        }
        let mut markers = records
            .iter()
            .map(|record| ArtifactUseReconcileMarker {
                filename: record.filename.clone(),
                session_id: record.marker.session_id,
                invocation_id: record.marker.invocation_id.clone(),
                bytes_sha256: record.bytes_sha256.clone(),
                file_device: record.file_identity.device,
                file_inode: record.file_identity.inode,
                disposition: reconciliation_disposition(
                    &self.locations,
                    selected_session_id,
                    cohort,
                    registry,
                    record,
                ),
            })
            .collect::<Vec<_>>();
        markers.sort_by(|left, right| left.filename.cmp(&right.filename));
        let mut plan = ArtifactUseReconcilePlan {
            schema_version: 1,
            selected_session_id,
            cohort: cohort.clone(),
            primary_root: self.locations.primary_root.clone(),
            checkout_root: self.locations.checkout_root.clone(),
            checkout_key: self.locations.checkout_key.clone(),
            primary_identity: self.locations.primary_identity.clone(),
            checkout_identity: self.locations.checkout_identity.clone(),
            marker_directory_identity: marker_directory_identity.clone(),
            registry_witness: registry.witness().clone(),
            markers,
            digest: String::new(),
        };
        let serialized = serde_json::to_vec(&plan)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        plan.digest = format!("{:x}", Sha256::digest(serialized));
        Ok((plan, records))
    }

    fn verify_inventory(&self, expected: &[ReconcileMarkerRecord]) -> io::Result<()> {
        self.locations.require_existing_unchanged()?;
        let (directory_identity, current) = read_reconcile_marker_inventory(&self.locations)?;
        if directory_identity != self.marker_directory_identity || current != expected {
            return Err(invalid_marker(
                "artifact-use marker inventory changed during apply",
            ));
        }
        Ok(())
    }
}

fn resolve_existing_locations(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseLocations> {
    let primary_root = primary_root.canonicalize()?;
    let checkout_root = checkout_root.canonicalize()?;
    let primary_identity = directory_identity(&primary_root)?;
    let primary_volume_uuid = capture_stable_volume_uuid(&primary_root, &primary_identity);
    let checkout_identity = directory_identity(&checkout_root)?;
    let checkout_volume_uuid = capture_stable_volume_uuid(&checkout_root, &checkout_identity);
    let checkout_key = checkout_key(&checkout_root)?;
    let state_dir = primary_root.join(".aethyme");
    let run_dir = state_dir.join("run");
    let runtime_dir = run_dir.join("artifact-use");
    for (path, label) in [
        (&state_dir, "repository state"),
        (&run_dir, "repository runtime"),
        (&runtime_dir, "artifact-use runtime"),
    ] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_dir() {
            return Err(invalid_marker(format!(
                "{label} is not an existing real directory: {}",
                path.display()
            )));
        }
        if path.canonicalize()? != *path {
            return Err(invalid_marker(format!(
                "{label} path changed or contains a symlink: {}",
                path.display()
            )));
        }
    }
    let marker_dir = runtime_dir.join(format!("{checkout_key}.markers"));
    let marker_metadata = fs::symlink_metadata(&marker_dir)?;
    if !marker_metadata.file_type().is_dir()
        || marker_dir.canonicalize()? != marker_dir
        || !marker_dir.starts_with(&runtime_dir)
    {
        return Err(invalid_marker(
            "artifact-use marker path is not an existing real child of the runtime directory",
        ));
    }
    Ok(ArtifactUseLocations {
        primary_root,
        primary_identity,
        primary_volume_uuid,
        checkout_root,
        checkout_identity,
        checkout_volume_uuid,
        runtime_dir: runtime_dir.clone(),
        layout_lock_path: runtime_dir.join(format!("{checkout_key}.init.lock")),
        lock_path: runtime_dir.join(format!("{checkout_key}.lock")),
        marker_dir,
        checkout_key,
    })
}

impl ArtifactUseLocations {
    fn require_existing_unchanged(&self) -> io::Result<()> {
        let current = resolve_existing_locations(&self.primary_root, &self.checkout_root)?;
        if current != *self {
            return Err(invalid_marker(
                "artifact-use primary, checkout, or marker layout changed while claims were held",
            ));
        }
        Ok(())
    }
}

fn open_existing_lock_readwrite(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    configure_nofollow(&mut options);
    let file = options.open(path)?;
    super::verify_named_lock_file(path, &file)?;
    Ok(file)
}

fn read_reconcile_marker_inventory(
    locations: &ArtifactUseLocations,
) -> io::Result<(DirectoryIdentity, Vec<ReconcileMarkerRecord>)> {
    let directory_metadata = fs::symlink_metadata(&locations.marker_dir)?;
    if !directory_metadata.file_type().is_dir()
        || locations.marker_dir.canonicalize()? != locations.marker_dir
    {
        return Err(invalid_marker(
            "artifact-use marker directory is not a real directory",
        ));
    }
    let directory_identity = metadata_identity(&directory_metadata)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&locations.marker_dir)? {
        let entry = entry?;
        if names.len() >= MAX_MARKERS_PER_CHECKOUT {
            return Err(invalid_marker(
                "artifact-use marker inventory exceeded its cap; retain the checkout",
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            invalid_marker("artifact-use marker inventory contains a non-UTF-8 name")
        })?;
        if !name.ends_with(".json") {
            return Err(invalid_marker(format!(
                "unexpected artifact-use marker entry {name:?}"
            )));
        }
        names.push(name);
    }
    names.sort_unstable();
    let mut records = Vec::with_capacity(names.len());
    for name in names {
        records.push(read_reconcile_marker_file(&locations.marker_dir, &name)?);
    }
    let after = fs::symlink_metadata(&locations.marker_dir)?;
    if metadata_identity(&after)? != directory_identity {
        return Err(invalid_marker(
            "artifact-use marker directory changed while it was inventoried",
        ));
    }
    Ok((directory_identity, records))
}

fn read_reconcile_marker_file(
    marker_dir: &Path,
    filename: &str,
) -> io::Result<ReconcileMarkerRecord> {
    read_reconcile_marker_file_with_handle(marker_dir, filename).map(|(record, _file)| record)
}

fn read_reconcile_marker_file_with_handle(
    marker_dir: &Path,
    filename: &str,
) -> io::Result<(ReconcileMarkerRecord, File)> {
    let nonce = filename
        .strip_suffix(".json")
        .ok_or_else(|| invalid_marker("artifact-use marker has an invalid filename"))?;
    if nonce.is_empty() || nonce.contains('/') || nonce.contains('\\') {
        return Err(invalid_marker(
            "artifact-use marker has an invalid nonce filename",
        ));
    }
    let path = marker_dir.join(filename);
    let mut file = open_existing_nofollow(&path)?;
    super::verify_named_lock_file(&path, &file)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > MAX_MARKER_BYTES {
        return Err(invalid_marker(
            "artifact-use marker is not a bounded regular file",
        ));
    }
    let before_identity = metadata_identity(&before)?;
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    super::verify_named_lock_file(&path, &file)?;
    if before.len() != after.len()
        || bytes.len() as u64 != after.len()
        || metadata_identity(&after)? != before_identity
    {
        return Err(invalid_marker(
            "artifact-use marker changed while it was read",
        ));
    }
    let marker = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_marker(format!("malformed artifact-use marker: {error}")))?;
    Ok((
        ReconcileMarkerRecord {
            filename: filename.to_owned(),
            marker,
            bytes_sha256: format!("{:x}", Sha256::digest(&bytes)),
            bytes,
            file_identity: before_identity,
        },
        file,
    ))
}

fn reconciliation_disposition(
    locations: &ArtifactUseLocations,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    record: &ReconcileMarkerRecord,
) -> ArtifactUseReconcileDisposition {
    let marker = &record.marker;
    let retain = |reason: &str| ArtifactUseReconcileDisposition::Retain {
        reason: reason.to_owned(),
    };
    let unknown = |reason: &str| ArtifactUseReconcileDisposition::Unknown {
        reason: reason.to_owned(),
    };
    let session_ids = cohort.session_ids();
    // A cleaned predecessor's marker named the checkout object that was
    // removed before this one existed, so it is matched against that
    // object's saved witness instead of the live checkout.
    let retired_witness = (!session_ids.contains(&marker.session_id))
        .then(|| cohort.retired_predecessor_witness(marker.session_id))
        .flatten()
        .filter(|witness| Path::new(&witness.worktree_path) == locations.checkout_root);
    let checkout_object =
        retired_witness.map_or(CheckoutObject::Live, |witness| CheckoutObject::Retired {
            device: witness.worktree_device,
            inode: witness.worktree_inode,
        });
    let checkout_device_witnessed = marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
        && cohort.witnesses_checkout_root_device(
            &locations.checkout_root,
            marker.checkout_device,
            marker.checkout_inode,
        );
    if let Some(reason) = marker_identity_mismatch_for(
        locations,
        marker,
        LegacyDevicePolicy::Review {
            checkout_device_witnessed,
        },
        checkout_object,
    ) {
        return retain(reason);
    }
    if record.filename != format!("{}.json", marker.nonce) {
        return retain("marker nonce does not match its filename");
    }
    // A predecessor that `--replace-stale` handed this checkout over from
    // worked in this same live object, so its marker is checked as live.
    if !session_ids.contains(&selected_session_id)
        || (!cohort.worked_in_live_checkout(marker.session_id) && retired_witness.is_none())
    {
        return retain("marker session is not in the exact closed checkout cohort");
    }
    // Schema 1 keeps the existing registry translation for its saved
    // primary device. Schema 2 is already bound to both current stable UUIDs
    // above, so require the validated witness for the current primary object.
    let (registry_device, registry_inode) = if marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
    {
        (marker.primary_device, marker.primary_inode)
    } else {
        (
            locations.primary_identity.device,
            locations.primary_identity.inode,
        )
    };
    // A legacy marker saved only a mount-scoped device number. Besides the
    // registry's history, the cohort's verified spawn witnesses may have seen
    // that number on this repository's `.git`.
    let legacy_device_witnessed = marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
        && cohort.witnesses_primary_git_device(&locations.primary_root, marker.primary_device);
    if !legacy_device_witnessed
        && !registry.matches_marker_identity(
            Path::new(&marker.primary_root),
            registry_device,
            registry_inode,
        )
    {
        return retain("primary device identity has no validated registry witness");
    }
    if marker.phase != ArtifactUsePhase::Running {
        return retain("pre-dispatch marker has no process absence proof");
    }
    let Some(process) = marker.process.as_ref() else {
        return unknown("running marker has no process identity");
    };
    if let Err(reason) = validate_reconciliation_process_identity(process) {
        return unknown(reason);
    }
    #[cfg(unix)]
    {
        match observe_process_identity(process) {
            ProcessIdentityObservation::Same => {
                return retain("recorded producer PID and start token are still present");
            }
            ProcessIdentityObservation::Unknown => {
                return unknown("producer PID/start identity could not be inspected");
            }
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused => {}
        }
        let process_group_absent = crate::gates::gate_process_group_absent(process.process_group);
        if !process_group_absent {
            return unknown("recorded process group is present or could not be proven absent");
        }
        let final_identity = observe_process_identity(process);
        if process_and_group_proof_allows_removal(final_identity, process_group_absent) {
            ArtifactUseReconcileDisposition::RemoveIfConfirmed
        } else {
            match final_identity {
                ProcessIdentityObservation::Same => {
                    retain("recorded producer PID/start token reappeared during proof")
                }
                ProcessIdentityObservation::Unknown => {
                    unknown("producer PID/start identity became unknown during proof")
                }
                ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused => {
                    unreachable!("absent/reused identities with an absent group are removable")
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        unknown("process absence proof is unavailable on this platform")
    }
}

/// Whether the recorded process and every member of its process group are
/// proven gone: the pid is absent or now belongs to a process with another
/// start token, and a signal-zero probe of the group answers `ESRCH`, with
/// the identity checked again after the group probe, as marker
/// reconciliation proves a producer gone. A recorded identity without a
/// usable start token, a process that cannot be inspected, a group still
/// present (or one that reused the id), and every non-Unix host prove
/// nothing. Sends no signal.
pub(crate) fn process_and_group_proven_gone(process: &ProcessStartIdentity) -> bool {
    if validate_reconciliation_process_identity(process).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        if !matches!(
            observe_process_identity(process),
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        ) {
            return false;
        }
        let process_group_absent = crate::gates::gate_process_group_absent(process.process_group);
        process_and_group_proof_allows_removal(
            observe_process_identity(process),
            process_group_absent,
        )
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProcessIdentityObservation {
    Absent,
    Same,
    Reused,
    Unknown,
}

fn process_and_group_proof_allows_removal(
    process: ProcessIdentityObservation,
    process_group_absent: bool,
) -> bool {
    process_group_absent
        && matches!(
            process,
            ProcessIdentityObservation::Absent | ProcessIdentityObservation::Reused
        )
}

fn validate_reconciliation_process_identity(
    process: &ProcessStartIdentity,
) -> Result<(), &'static str> {
    if process.pid <= 1 || process.process_group <= 1 {
        return Err("recorded PID or process group is invalid");
    }
    if process.start_time.is_none() {
        return Err("recorded process start token is unavailable");
    }
    let expected_clock = if cfg!(target_os = "macos") {
        Some("macos_epoch_microseconds")
    } else if cfg!(target_os = "linux") {
        Some("linux_clock_ticks")
    } else {
        None
    };
    if expected_clock != Some(process.start_time_clock.as_str()) {
        return Err("recorded process start-token clock is unsupported");
    }
    Ok(())
}

#[cfg(unix)]
fn observe_process_identity(process: &ProcessStartIdentity) -> ProcessIdentityObservation {
    // Callers validate PID and clock before reaching this non-signalling probe.
    // SAFETY: signal zero observes the process id and sends no signal.
    let result = unsafe { libc::kill(process.pid, 0) };
    if result != 0 {
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ESRCH) => return ProcessIdentityObservation::Absent,
            Some(libc::EPERM) => {}
            _ => return ProcessIdentityObservation::Unknown,
        }
    }
    classify_process_start_observation(
        process.start_time,
        &process.start_time_clock,
        process_start_token(process.pid),
    )
}

fn classify_process_start_observation(
    expected_start_time: Option<u64>,
    expected_clock: &str,
    observed: io::Result<(Option<u64>, &'static str)>,
) -> ProcessIdentityObservation {
    match (expected_start_time, observed) {
        (Some(expected), Ok((Some(start_time), clock))) if clock == expected_clock => {
            if start_time == expected {
                ProcessIdentityObservation::Same
            } else {
                ProcessIdentityObservation::Reused
            }
        }
        _ => ProcessIdentityObservation::Unknown,
    }
}

fn metadata_identity(
    #[cfg(any(unix, windows))] metadata: &fs::Metadata,
    #[cfg(not(any(unix, windows)))] _metadata: &fs::Metadata,
) -> io::Result<DirectoryIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirectoryIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let device = metadata.volume_serial_number().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use volume identity is unavailable",
            )
        })?;
        let inode = metadata.file_index().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use file identity is unavailable",
            )
        })?;
        Ok(DirectoryIdentity {
            device: u64::from(device),
            inode,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use file identity is unavailable",
        ))
    }
}

fn invalid_marker(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Make a bounded, nonblocking exclusive attempt for a future reclaimer. Any
/// marker, malformed entry, cap overflow, or I/O error must retain the
/// checkout; this function never deletes or repairs markers. Non-Unix
/// targets return `ProtocolUnavailable` permanently, regardless of inventory.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn try_artifact_use_reclaimer(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseReclaimTry> {
    if !cfg!(unix) {
        return Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::ProtocolUnavailable,
        ));
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let Some(lock) = locations.try_exclusive_checkout_lock()? else {
        return Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::Contended,
        ));
    };
    locations.require_unchanged()?;
    let (markers, legacy_device_renumbered) = read_marker_inventory(&locations)?;
    locations.require_unchanged()?;
    for _ in 0..legacy_device_renumbered {
        crate::phase_telemetry::add("artifact_use_marker_legacy_device_renumber", Duration::ZERO);
    }
    if markers.is_empty() {
        Ok(ArtifactUseReclaimTry::Acquired(ArtifactUseReclaimer {
            _lock: lock,
        }))
    } else {
        Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::UnknownProducer {
                markers,
                legacy_device_renumbered,
            },
        ))
    }
}

/// Every marker in the checkout's inventory, plus how many of them matched
/// only through rule [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`].
#[cfg_attr(not(test), allow(dead_code))]
fn read_marker_inventory(
    locations: &ArtifactUseLocations,
) -> io::Result<(Vec<ArtifactUseMarker>, usize)> {
    let directory_metadata = match fs::symlink_metadata(&locations.marker_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker directory disappeared during inventory; retain the checkout",
            ));
        }
        Err(error) => return Err(error),
    };
    if !directory_metadata.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "artifact-use marker path is not a real directory",
        ));
    }
    locations.ensure_marker_dir()?;

    let entries = fs::read_dir(&locations.marker_dir)?;
    let mut markers = Vec::new();
    let mut legacy_device_renumbered = 0_usize;
    let mut count = 0_usize;
    for entry in entries {
        let entry = entry?;
        count += 1;
        if count > MAX_MARKERS_PER_CHECKOUT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker inventory exceeded its cap; retain the checkout",
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker inventory contains a non-UTF-8 name",
            )
        })?;
        let Some(nonce) = name.strip_suffix(".json") else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected artifact-use marker entry {name:?}"),
            ));
        };
        if nonce.is_empty() || nonce.contains('/') || nonce.contains('\\') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker has an invalid nonce filename",
            ));
        }
        let path = entry.path();
        let marker = read_marker_file(&path)?;
        let device_renumbered = locations.inventory_marker_for(&marker)?;
        if marker.nonce != nonce {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker nonce does not match its filename",
            ));
        }
        if device_renumbered {
            legacy_device_renumbered += 1;
        }
        markers.push(marker);
    }
    Ok((markers, legacy_device_renumbered))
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

#[cfg_attr(not(test), allow(dead_code))]
fn read_marker_file(path: &Path) -> io::Result<ArtifactUseMarker> {
    let mut file = open_existing_nofollow(path)?;
    super::verify_named_lock_file(path, &file)?;
    let before = file.metadata()?;
    if before.len() > MAX_MARKER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker exceeds its bounded record size",
        ));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    super::verify_named_lock_file(path, &file)?;
    if before.len() != after.len() || bytes.len() as u64 != after.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker changed while it was read",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn create_marker_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    configure_nofollow(&mut options);
    let file = options.open(path)?;
    super::verify_named_lock_file(path, &file)?;
    Ok(file)
}

#[cfg_attr(not(test), allow(dead_code))]
fn open_existing_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    configure_nofollow(&mut options);
    options.open(path)
}

fn configure_nofollow(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open a reparse point itself; metadata verification rejects it.
        options.custom_flags(0x0020_0000);
    }
}

fn write_new_marker(
    path: &Path,
    file: &File,
    marker: &ArtifactUseMarker,
    marker_dir: &Path,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(marker)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker exceeds its bounded record size",
        ));
    }
    let mut file = file;
    file.write_all(&bytes)?;
    file.sync_all()?;
    super::verify_named_lock_file(path, file)?;
    sync_directory(marker_dir)
}

fn remove_new_marker(path: &Path, file: &File, marker_dir: &Path) -> io::Result<()> {
    super::verify_named_lock_file(path, file)?;
    fs::remove_file(path)?;
    sync_directory(marker_dir)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use admission requires durable directory sync",
        ))
    }
}

fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn path_text(path: &Path) -> io::Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use root path is not representable as UTF-8",
        )
    })
}

fn checkout_key(checkout_root: &Path) -> io::Result<String> {
    let root = checkout_root.as_os_str().as_encoded_bytes();
    let mut digest = Sha256::new();
    digest.update(b"aethyme-artifact-use-v1\0");
    digest.update(root);
    Ok(format!("{:x}", digest.finalize()))
}

fn next_nonce() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_MARKER_NONCE.fetch_add(1, Ordering::Relaxed);
    format!("{:08x}-{now:032x}-{sequence:016x}", std::process::id())
}

fn directory_identity(path: &Path) -> io::Result<DirectoryIdentity> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("artifact-use root is not a directory: {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirectoryIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let device = metadata.volume_serial_number().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use root volume identity is unavailable",
            )
        })?;
        let inode = metadata.file_index().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use root file identity is unavailable",
            )
        })?;
        Ok(DirectoryIdentity {
            device: u64::from(device),
            inode,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use root identity is unavailable on this platform",
        ))
    }
}

fn process_start_token(pid: i32) -> io::Result<(Option<u64>, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process ID must be positive",
            ));
        }
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a writable buffer of exactly `size` bytes, and
        // proc_pidinfo writes at most `size` bytes into it.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return Ok((None, "macos_epoch_microseconds"));
        }
        // SAFETY: the buffer was zero-initialized and then fully written, and
        // proc_bsdinfo is plain integers and byte arrays, valid for any bits.
        let info = unsafe { info.assume_init() };
        let start_time = info
            .pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec);
        Ok((Some(start_time), "macos_epoch_microseconds"))
    }
    #[cfg(target_os = "linux")]
    {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process ID must be positive",
            ));
        }
        let stat = match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((None, "linux_clock_ticks"));
            }
            Err(error) => return Err(error),
        };
        let tail = stat.rsplit_once(')').map(|(_, tail)| tail).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "malformed Linux process stat")
        })?;
        let start_time = tail
            .split_whitespace()
            .nth(19)
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing Linux process start time",
                )
            })?;
        Ok((Some(start_time), "linux_clock_ticks"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        Ok((None, "unavailable"))
    }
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

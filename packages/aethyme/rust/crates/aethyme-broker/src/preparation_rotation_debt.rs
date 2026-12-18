//! Durable, repository-scoped intent for shared preparation-cache rotation.
//!
//! The record is an immutable witness in the cache root. It is published with
//! a no-replace rename and is removed only after the old store is gone and the
//! replacement store is a new, empty directory on the same filesystem. Every
//! mutation requires the caller to hold the repository's preparation-cache
//! lease for its full duration.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{self, MaybeUninit};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const SCHEMA: &str = "aethyme.preparation-cache-rotation-debt";
const VERSION: u8 = 1;
const MAX_RECORD_BYTES: u64 = 8 * 1024;
const MAX_ROOT_IDENTITY_BYTES: usize = 512;
const RECORD_PREFIX: &str = ".aethyme-preparation-rotation-";
const SCRATCH_SUFFIX: &str = ".scratch";
const FRESH_STAGE_PREFIX: &str = ".aethyme-preparation-stage-";
const FRESH_STAGE_SCHEMA: &str = "aethyme.preparation-cache-fresh-stage";
const FRESH_STAGE_VERSION: u8 = 1;
const DIRECTORY_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectoryIdentity {
    device: u64,
    inode: u64,
    filesystem_id: String,
}

impl DirectoryIdentity {
    pub(crate) fn capture(path: &Path) -> io::Result<Self> {
        let directory = open_directory(path)?;
        identity_for_directory(&directory)
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(|error| {
            invalid_record(&format!("could not encode cache-root identity: {error}"))
        })
    }

    fn validate(&self) -> io::Result<()> {
        if !is_hex(&self.filesystem_id, 2, 128) || !self.filesystem_id.len().is_multiple_of(2) {
            return Err(invalid_record("filesystem identity is malformed"));
        }
        Ok(())
    }

    /// Same inode on the same filesystem (see [`Self::same_filesystem`]).
    fn same_directory(&self, other: &Self) -> bool {
        self.inode == other.inode && self.same_filesystem(other)
    }

    /// Equal device number and filesystem ID, or two filesystem keys a
    /// rotation recovery in progress on this thread proved to name the live
    /// volume (see [`RenumberedVolume`]). Outside such a recovery this is the
    /// exact comparison.
    pub(crate) fn same_filesystem(&self, other: &Self) -> bool {
        (self.device == other.device && self.filesystem_id == other.filesystem_id)
            || VOLUME_PROOF.with(|proof| {
                proof
                    .borrow()
                    .renumbered
                    .as_ref()
                    .is_some_and(|volume| volume.equates(self, other))
            })
    }

    fn filesystem_key(&self) -> (u64, &str) {
        (self.device, &self.filesystem_id)
    }

    /// Device number and filesystem ID both come from the mount, and macOS
    /// renumbers a volume when it reconnects, so a saved identity can only
    /// keep naming a directory through its inode.
    fn same_inode(&self, other: &Self) -> bool {
        self.inode == other.inode
    }
}

/// Filesystem keys (device number and filesystem ID) that one recovery pass
/// proved name the same volume as the cache root shows now. macOS gives an
/// external volume a new device number (and so a new filesystem ID) when it
/// returns in another disk slot; every debt payload, in-cache witness, stage
/// intent, stage proof and tree witness saved before that names an old key,
/// and the exact comparison refused all of them forever.
///
/// The proof is made once per recovery call (`prove_renumbered_debt_volume`)
/// and held only for that call through [`RenumberedVolumeScope`]. Every key
/// in it is bound to the live volume UUID: the key the debt saved, proven by
/// a recorded UUID or the root marker, and any key recorded for this cache
/// root under that same UUID by an earlier re-proven recovery (so a second
/// renumber before the debt completes is proven too). It equates these keys
/// with each other and with the live key, and nothing else: inode numbers
/// still have to match and any other key still differs. Linux and every other
/// target never establish one, because they have no stable volume
/// identifier; their comparison stays exact.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RenumberedVolume {
    saved_keys: Vec<(u64, String)>,
    live_key: (u64, String),
}

impl RenumberedVolume {
    fn new(saved: &DirectoryIdentity, live: &DirectoryIdentity) -> Self {
        Self {
            saved_keys: vec![(saved.device, saved.filesystem_id.clone())],
            live_key: (live.device, live.filesystem_id.clone()),
        }
    }

    /// Add a key recorded under the live volume UUID.
    fn with_key(mut self, key: (u64, String)) -> Self {
        if key != self.live_key && !self.saved_keys.contains(&key) {
            self.saved_keys.push(key);
        }
        self
    }

    fn proves(&self, key: (u64, &str)) -> bool {
        (self.live_key.0, self.live_key.1.as_str()) == key
            || self
                .saved_keys
                .iter()
                .any(|(device, filesystem_id)| (*device, filesystem_id.as_str()) == key)
    }

    fn equates(&self, left: &DirectoryIdentity, right: &DirectoryIdentity) -> bool {
        self.proves(left.filesystem_key()) && self.proves(right.filesystem_key())
    }
}

/// What one recovery call established about renumbered records: the proven
/// volume, or the condition a proof that was attempted but not required
/// failed on, so a record that does need it is refused with that condition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct VolumeProof {
    renumbered: Option<RenumberedVolume>,
    unproven: Option<&'static str>,
}

thread_local! {
    /// The proof of the recovery call running on this thread, if any.
    /// Rotation recovery runs on the caller's thread and never hands its
    /// records to another one.
    static VOLUME_PROOF: std::cell::RefCell<VolumeProof> =
        std::cell::RefCell::new(VolumeProof::default());
}

/// Holds a [`VolumeProof`] for one recovery call and restores the previous
/// one when dropped, including on early return or panic, so scopes nest.
struct RenumberedVolumeScope(Option<VolumeProof>);

impl RenumberedVolumeScope {
    fn enter(proof: VolumeProof) -> Self {
        Self(Some(VOLUME_PROOF.with(|current| current.replace(proof))))
    }
}

impl Drop for RenumberedVolumeScope {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            VOLUME_PROOF.with(|current| *current.borrow_mut() = previous);
        }
    }
}

/// A refusal to re-prove renumbered rotation records. Carried inside the
/// `io::Error` so that the recovery entry point counts it exactly once, under
/// its condition, and diagnostic reads elsewhere never count anything.
#[derive(Debug)]
struct DebtVolumeRefusal {
    condition: &'static str,
    message: String,
}

impl std::fmt::Display for DebtVolumeRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DebtVolumeRefusal {}

fn debt_volume_refusal(condition: &'static str, message: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        DebtVolumeRefusal { condition, message },
    )
}

/// The refusal condition carried by `error`, if it is a debt re-proof refusal.
fn debt_volume_refusal_condition(error: &io::Error) -> Option<&'static str> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<DebtVolumeRefusal>())
        .map(|refusal| refusal.condition)
}

const PREPARATION_ROOT_MARKER: &str = ".aethyme-preparation-cache-root-v2";
const PREPARATION_ROOT_LOCK: &str = ".aethyme-preparation-cache-root.lock";
const PREPARATION_ROOT_MARKER_SCHEMA: &str = "aethyme.preparation-cache-root";
const PREPARATION_ROOT_MARKER_VERSION: u8 = 2;
const PREPARATION_ROOT_LOCK_WAIT: Duration = Duration::from_secs(5);
const PREPARATION_ROOT_MAX_ENTRIES: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PreparationCacheRootMarker {
    schema: String,
    version: u8,
    root_path: PathBuf,
    root_identity: DirectoryIdentity,
    coordinator_db_path: PathBuf,
    nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreparationCacheRootCaptureState {
    Uninitialized,
    Marked {
        coordinator_db_path: PathBuf,
        nonce: String,
        cache_root_identity: Option<Vec<u8>>,
    },
}

#[derive(Debug)]
pub(crate) struct PreparationCacheRootCapture {
    pub(crate) directory: File,
    pub(crate) identity: Vec<u8>,
    pub(crate) state: PreparationCacheRootCaptureState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InitializedPreparationCacheRoot {
    pub(crate) nonce: String,
    pub(crate) root_identity: Vec<u8>,
    pub(crate) cache_root_identity: Vec<u8>,
    pub(crate) coordinator_db_path: PathBuf,
}

/// Capture an existing, canonical directory without creating or repairing any
/// state. A missing marker is represented as Uninitialized; callers may
/// promote it only from an explicit writable open while holding the repository
/// preparation-cache lease.
pub(crate) fn capture_preparation_cache_root(
    path: &Path,
) -> io::Result<PreparationCacheRootCapture> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path.to_str().is_none()
        || path.as_os_str().as_bytes().len() > 4096
    {
        return Err(invalid_record(
            "preparation-cache override must be a bounded absolute UTF-8 directory path",
        ));
    }
    let canonical = std::fs::canonicalize(path)?;
    if canonical != path {
        return Err(invalid_record(
            "preparation-cache override must already be canonical",
        ));
    }
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let directory = open_real_directory_chain(path, deadline)?;
    let identity = identity_for_directory(&directory)?;
    ensure_cache_root_path_identity(path, &directory, &identity, deadline)?;
    let identity_bytes = identity.encode()?;
    let state = read_preparation_cache_root_state(path, &directory, &identity, deadline)?;
    ensure_cache_root_path_identity(path, &directory, &identity, deadline)?;
    Ok(PreparationCacheRootCapture {
        directory,
        identity: identity_bytes,
        state,
    })
}

/// Re-read ownership and namespace state through the already pinned root.
/// Every call checks the path binding before and after reading current state;
/// neither marker contents nor successful validation are cached across mutations.
pub(crate) fn recheck_preparation_cache_root(
    path: &Path,
    pinned_directory: &File,
    expected_root_identity: &[u8],
) -> io::Result<PreparationCacheRootCaptureState> {
    let identity = decode_directory_identity(expected_root_identity)?;
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    ensure_cache_root_path_identity(path, pinned_directory, &identity, deadline)?;
    let state = read_preparation_cache_root_state(path, pinned_directory, &identity, deadline)?;
    ensure_cache_root_path_identity(path, pinned_directory, &identity, deadline)?;
    Ok(state)
}

fn read_preparation_cache_root_state(
    path: &Path,
    directory: &File,
    identity: &DirectoryIdentity,
    deadline: Instant,
) -> io::Result<PreparationCacheRootCaptureState> {
    let lock_name = component(PREPARATION_ROOT_LOCK)?;
    let lock = read_component(directory.as_raw_fd(), &lock_name)?;
    if lock.as_ref().is_some_and(|lock| !lock.bytes.is_empty()) {
        return Err(invalid_record("preparation-cache root lock is not empty"));
    }

    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let marker_read = read_component(directory.as_raw_fd(), &marker_name)?;
    let state = match marker_read {
        None => {
            let mut allowed = Vec::new();
            if lock.is_some() {
                allowed.push(PREPARATION_ROOT_LOCK.as_bytes());
            }
            if !preparation_root_contains_only_names(directory, &allowed, deadline)? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root contains unowned entries",
                ));
            }
            PreparationCacheRootCaptureState::Uninitialized
        }
        Some(marker) => {
            let parsed = decode_preparation_cache_root_marker(&marker.bytes, path, identity)?;
            if lock.is_none() {
                return Err(invalid_record(
                    "initialized preparation-cache root has no stable lock file",
                ));
            }
            let child_name = preparation_cache_child_component(&parsed.nonce)?;
            let child_identity = directory_identity_at(directory.as_raw_fd(), &child_name)?
                .map(|child| child.encode())
                .transpose()?;
            let mut allowed = vec![
                PREPARATION_ROOT_LOCK.as_bytes(),
                PREPARATION_ROOT_MARKER.as_bytes(),
            ];
            if child_identity.is_some() {
                allowed.push(child_name.to_bytes());
            }
            allowed.push(b".DS_Store");
            if !preparation_root_contains_only_names(directory, &allowed, deadline)? {
                return Err(invalid_record(
                    "initialized preparation-cache root contains unknown entries",
                ));
            }
            PreparationCacheRootCaptureState::Marked {
                coordinator_db_path: parsed.coordinator_db_path,
                nonce: parsed.nonce,
                cache_root_identity: child_identity,
            }
        }
    };
    Ok(state)
}

/// Create or open one private cache-root child beneath a pinned, owner-bound
/// worktree placement directory. Existing entries are opened without following
/// symlinks; their cache-root marker is validated by the caller before use.
pub(crate) fn ensure_preparation_cache_root_child(
    parent_path: &Path,
    child_name: &str,
    expected_parent_identity: &[u8],
) -> io::Result<()> {
    let expected_parent = decode_directory_identity(expected_parent_identity)?;
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let parent = open_real_directory_chain(parent_path, deadline)?;
    let parent_identity = identity_for_directory(&parent)?;
    if !parent_identity.same_directory(&expected_parent) {
        return Err(invalid_record(
            "worktree placement root changed before cache-root creation",
        ));
    }
    let child_name = component(child_name)?;
    let child = match open_directory_at(parent.as_raw_fd(), &child_name) {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // SAFETY: parent is pinned and child_name is a validated single
            // component. mkdirat cannot follow or replace another entry.
            let created = if unsafe {
                libc::mkdirat(
                    parent.as_raw_fd(),
                    child_name.as_ptr(),
                    0o700 as libc::mode_t,
                )
            } == 0
            {
                true
            } else {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
                false
            };
            if created {
                normalize_created_directory_mode(
                    parent.as_raw_fd(),
                    &child_name,
                    0o700 as libc::mode_t,
                )?;
                parent.sync_all()?;
            }
            open_directory_at(parent.as_raw_fd(), &child_name)?
        }
        Err(error) => return Err(error),
    };
    identity_for_directory(&child)?;
    ensure_cache_root_path_identity(parent_path, &parent, &expected_parent, deadline)
}

/// Preserve the former standalone check for the path-walk regression baseline.
#[cfg(test)]
pub(crate) fn validate_preparation_cache_root_handle(
    path: &Path,
    pinned_directory: &File,
    expected_root_identity: &[u8],
) -> io::Result<()> {
    let expected_identity = decode_directory_identity(expected_root_identity)?;
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)
}

pub(crate) fn initialize_preparation_cache_root(
    path: &Path,
    expected_root_identity: &[u8],
    pinned_directory: &File,
    coordinator_db_path: &Path,
    journal_has_rows_under_root: impl Fn() -> io::Result<bool>,
) -> io::Result<InitializedPreparationCacheRoot> {
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let expected_identity = decode_directory_identity(expected_root_identity)?;
    let pinned_identity = identity_for_directory(pinned_directory)?;
    if !pinned_identity.same_directory(&expected_identity) {
        return Err(invalid_record(
            "pinned preparation-cache root identity changed before initialization",
        ));
    }
    validate_coordinator_db_path(coordinator_db_path)?;
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
    let lock_name = component(PREPARATION_ROOT_LOCK)?;
    let lock = open_or_create_preparation_root_lock(pinned_directory, &lock_name)?;
    acquire_preparation_root_lock(&lock, deadline)?;
    ensure_component_identity(
        pinned_directory.as_raw_fd(),
        &lock_name,
        file_identity(&lock)?,
    )?;
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;

    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let (marker, marker_before) = match read_component(pinned_directory.as_raw_fd(), &marker_name)?
    {
        Some(read) => {
            let marker =
                decode_preparation_cache_root_marker(&read.bytes, path, &expected_identity)?;
            if marker.coordinator_db_path != coordinator_db_path {
                return Err(invalid_record(
                    "preparation-cache root is bound to a different host-resource database path",
                ));
            }
            (marker, read)
        }
        None => {
            if !preparation_root_contains_only_names(
                pinned_directory,
                &[PREPARATION_ROOT_LOCK.as_bytes()],
                deadline,
            )? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root contains unowned entries",
                ));
            }
            if journal_has_rows_under_root()? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root has prior rotation journal state",
                ));
            }
            ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
            let marker = PreparationCacheRootMarker {
                schema: PREPARATION_ROOT_MARKER_SCHEMA.to_owned(),
                version: PREPARATION_ROOT_MARKER_VERSION,
                root_path: path.to_path_buf(),
                root_identity: expected_identity.clone(),
                coordinator_db_path: coordinator_db_path.to_path_buf(),
                nonce: random_nonce()?,
            };
            let bytes = serde_json::to_vec(&marker)
                .map_err(|error| invalid_record(&format!("cannot encode root marker: {error}")))?;
            if bytes.len() > MAX_RECORD_BYTES as usize {
                return Err(invalid_record("preparation-cache root marker is too large"));
            }
            let mut file = create_regular_exclusive(pinned_directory.as_raw_fd(), &marker_name)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            pinned_directory.sync_all()?;
            let read = read_component(pinned_directory.as_raw_fd(), &marker_name)?
                .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
            if read.bytes != bytes {
                return Err(invalid_record(
                    "preparation-cache root marker changed after publication",
                ));
            }
            (marker, read)
        }
    };

    let child_name = preparation_cache_child_component(&marker.nonce)?;
    let child = match directory_identity_at(pinned_directory.as_raw_fd(), &child_name)? {
        Some(identity) => {
            let directory = open_directory_at(pinned_directory.as_raw_fd(), &child_name)?;
            let actual = identity_for_directory(&directory)?;
            if !actual.same_directory(&identity) {
                return Err(invalid_record(
                    "preparation-cache namespace changed while opening",
                ));
            }
            (directory, actual)
        }
        None => {
            if journal_has_rows_under_root()? {
                return Err(invalid_record(
                    "preparation-cache namespace is absent while rotation journal state remains",
                ));
            }
            let current_marker = read_component(pinned_directory.as_raw_fd(), &marker_name)?
                .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
            if current_marker.identity != marker_before.identity
                || current_marker.bytes != marker_before.bytes
            {
                return Err(invalid_record(
                    "preparation-cache root marker changed before namespace creation",
                ));
            }
            if !preparation_root_contains_only_names(
                pinned_directory,
                &[
                    PREPARATION_ROOT_LOCK.as_bytes(),
                    PREPARATION_ROOT_MARKER.as_bytes(),
                    b".DS_Store",
                ],
                deadline,
            )? {
                return Err(invalid_record(
                    "preparation-cache root contains unknown entries before namespace creation",
                ));
            }
            ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
            // SAFETY: pinned_directory is a live directory descriptor and
            // child_name is a NUL-terminated single component.
            if unsafe {
                libc::mkdirat(
                    pinned_directory.as_raw_fd(),
                    child_name.as_ptr(),
                    0o700 as libc::mode_t,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            normalize_created_directory_mode(
                pinned_directory.as_raw_fd(),
                &child_name,
                0o700 as libc::mode_t,
            )?;
            pinned_directory.sync_all()?;
            let directory = open_directory_at(pinned_directory.as_raw_fd(), &child_name)?;
            let identity = identity_for_directory(&directory)?;
            (directory, identity)
        }
    };
    let child_identity = child.1.encode()?;
    if !preparation_root_contains_only_names(
        pinned_directory,
        &[
            PREPARATION_ROOT_LOCK.as_bytes(),
            PREPARATION_ROOT_MARKER.as_bytes(),
            child_name.to_bytes(),
            b".DS_Store",
        ],
        deadline,
    )? {
        return Err(invalid_record(
            "initialized preparation-cache root contains unknown entries",
        ));
    }
    let marker_after = read_component(pinned_directory.as_raw_fd(), &marker_name)?
        .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
    let validated_after =
        decode_preparation_cache_root_marker(&marker_after.bytes, path, &expected_identity)?;
    if validated_after != marker || marker_before.identity != marker_after.identity {
        return Err(invalid_record(
            "preparation-cache root marker changed during initialization",
        ));
    }
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
    Ok(InitializedPreparationCacheRoot {
        nonce: marker.nonce,
        root_identity: expected_identity.encode()?,
        cache_root_identity: child_identity,
        coordinator_db_path: marker.coordinator_db_path,
    })
}

fn validate_coordinator_db_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path.file_name().is_none()
        || path.to_str().is_none()
        || path.as_os_str().as_bytes().len() > 4096
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(invalid_record(
            "captured host-resource database path is not canonical and bounded",
        ));
    }
    Ok(())
}

fn decode_directory_identity(bytes: &[u8]) -> io::Result<DirectoryIdentity> {
    if bytes.is_empty() || bytes.len() > MAX_ROOT_IDENTITY_BYTES {
        return Err(invalid_record(
            "captured preparation-cache root identity is invalid",
        ));
    }
    let identity: DirectoryIdentity = serde_json::from_slice(bytes).map_err(|error| {
        invalid_record(&format!("captured root identity is malformed: {error}"))
    })?;
    identity.validate()?;
    if identity.encode()? != bytes {
        return Err(invalid_record(
            "captured preparation-cache root identity is not canonical",
        ));
    }
    Ok(identity)
}

fn decode_preparation_cache_root_marker(
    bytes: &[u8],
    expected_path: &Path,
    expected_identity: &DirectoryIdentity,
) -> io::Result<PreparationCacheRootMarker> {
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES as usize {
        return Err(invalid_record(
            "preparation-cache root marker has invalid size",
        ));
    }
    let marker: PreparationCacheRootMarker = serde_json::from_slice(bytes).map_err(|error| {
        invalid_record(&format!(
            "preparation-cache root marker is malformed: {error}"
        ))
    })?;
    if marker.schema != PREPARATION_ROOT_MARKER_SCHEMA
        || marker.version != PREPARATION_ROOT_MARKER_VERSION
        || marker.root_path != expected_path
        // The marker was read through this directory's own handle and names
        // this path, so its inode is what shows it was written here rather
        // than copied in. Live identities are still compared exactly elsewhere.
        || !marker.root_identity.same_inode(expected_identity)
        || !is_hex(&marker.nonce, 64, 64)
        || serde_json::to_vec(&marker)
            .map_err(|error| invalid_record(&format!("cannot validate root marker: {error}")))?
            != bytes
    {
        return Err(invalid_record(
            "preparation-cache root marker does not match its pinned directory",
        ));
    }
    Ok(marker)
}

fn preparation_cache_child_component(nonce: &str) -> io::Result<CString> {
    if !is_hex(nonce, 64, 64) {
        return Err(invalid_record("preparation-cache root nonce is malformed"));
    }
    component(&format!(".aethyme-preparation-cache-{nonce}"))
}

fn random_nonce() -> io::Result<String> {
    let mut bytes = [0_u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(encode_hex(&bytes))
}

fn file_identity(file: &File) -> io::Result<FileIdentity> {
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) || metadata.len() != 0 {
        return Err(invalid_record(
            "preparation-cache root lock must be a private empty regular file",
        ));
    }
    Ok(FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

fn open_or_create_preparation_root_lock(directory: &File, name: &CStr) -> io::Result<File> {
    // SAFETY: `directory` owns an open directory descriptor and `name` is a
    // NUL-terminated component. O_NOFOLLOW prevents opening a symlink, and
    // O_EXCL makes the create attempt fail rather than replace an existing file.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR
                | libc::O_CREAT
                | libc::O_EXCL
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
            0o600 as libc::mode_t as libc::c_uint,
        )
    };
    let (fd, created) = if fd >= 0 {
        (fd, true)
    } else {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        // SAFETY: `directory` owns an open directory descriptor and `name` is a
        // NUL-terminated component. O_NOFOLLOW rejects a symlink replacement.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        (fd, false)
    };
    // SAFETY: fd is the fresh descriptor returned by successful openat above.
    let lock = unsafe { File::from_raw_fd(fd) };
    if created {
        normalize_created_file_mode(&lock, 0o600 as libc::mode_t)?;
    }
    let identity = file_identity(&lock)?;
    ensure_component_identity(directory.as_raw_fd(), name, identity)?;
    if created {
        lock.sync_all()?;
        directory.sync_all()?;
    }
    Ok(lock)
}

fn acquire_preparation_root_lock(lock: &File, deadline: Instant) -> io::Result<()> {
    loop {
        // SAFETY: flock operates on a live descriptor and does not dereference
        // memory owned by this crate.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        let lock_busy = error
            .raw_os_error()
            .is_some_and(|code| code == libc::EWOULDBLOCK || code == libc::EAGAIN);
        if !lock_busy || Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ensure_cache_root_path_identity(
    path: &Path,
    pinned_directory: &File,
    expected_identity: &DirectoryIdentity,
    deadline: Instant,
) -> io::Result<()> {
    if std::fs::canonicalize(path)? != path {
        return Err(invalid_record(
            "preparation-cache root path is no longer canonical",
        ));
    }
    let path_directory = open_real_directory_chain(path, deadline)?;
    let pinned_identity = identity_for_directory(pinned_directory)?;
    let current_identity = identity_for_directory(&path_directory)?;
    if !pinned_identity.same_directory(expected_identity)
        || !current_identity.same_directory(expected_identity)
    {
        return Err(invalid_record(
            "preparation-cache root path was replaced during initialization",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RotationDebt {
    schema: String,
    version: u8,
    repository: String,
    transaction: String,
    cache_root: DirectoryIdentity,
    original_store: DirectoryIdentity,
    retired_component: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
enum FreshStageSource {
    CanonicalOriginal,
    RetiredOriginal,
    LegacyAdoption,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct FreshStageIntent {
    schema: String,
    version: u8,
    debt: RotationDebt,
    source: FreshStageSource,
    adopted_identity: Option<DirectoryIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct FreshStageProof {
    schema: String,
    version: u8,
    debt: RotationDebt,
    source: FreshStageSource,
    fresh_store: DirectoryIdentity,
}

impl FreshStageIntent {
    fn new(
        debt: &RotationDebt,
        source: FreshStageSource,
        adopted_identity: Option<DirectoryIdentity>,
    ) -> Self {
        Self {
            schema: FRESH_STAGE_SCHEMA.to_owned(),
            version: FRESH_STAGE_VERSION,
            debt: debt.clone(),
            source,
            adopted_identity,
        }
    }

    fn validate(&self, expected: &RotationDebt) -> io::Result<()> {
        self.debt.validate()?;
        let adoption_is_valid = match (&self.source, &self.adopted_identity) {
            (FreshStageSource::LegacyAdoption, Some(identity)) => {
                identity.validate()?;
                if let Some(error) =
                    unproven_record_key(identity, &self.debt.cache_root, "fresh-stage intent")
                {
                    return Err(error);
                }
                identity.same_filesystem(&self.debt.cache_root)
            }
            (FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal, None) => true,
            _ => false,
        };
        if self.schema != FRESH_STAGE_SCHEMA
            || self.version != FRESH_STAGE_VERSION
            || self.debt != *expected
            || !adoption_is_valid
        {
            return Err(invalid_record("fresh-store stage intent is inconsistent"));
        }
        Ok(())
    }
}

impl FreshStageProof {
    fn new(intent: &FreshStageIntent, fresh_store: DirectoryIdentity) -> io::Result<Self> {
        let proof = Self {
            schema: FRESH_STAGE_SCHEMA.to_owned(),
            version: FRESH_STAGE_VERSION,
            debt: intent.debt.clone(),
            source: intent.source.clone(),
            fresh_store,
        };
        proof.validate(&intent.debt)?;
        Ok(proof)
    }

    fn validate(&self, expected: &RotationDebt) -> io::Result<()> {
        self.debt.validate()?;
        self.fresh_store.validate()?;
        if let Some(error) = unproven_record_key(
            &self.fresh_store,
            &self.debt.cache_root,
            "fresh-stage proof",
        ) {
            return Err(error);
        }
        if self.schema != FRESH_STAGE_SCHEMA
            || self.version != FRESH_STAGE_VERSION
            || self.debt != *expected
            || !self.fresh_store.same_filesystem(&self.debt.cache_root)
        {
            return Err(invalid_record("fresh-store stage proof is inconsistent"));
        }
        Ok(())
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|error| {
            invalid_record(&format!("could not encode fresh-store proof: {error}"))
        })?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(invalid_record("fresh-store proof exceeds its size limit"));
        }
        Ok(bytes)
    }
}

impl RotationDebt {
    pub(crate) fn new(
        repository: &str,
        transaction: &str,
        cache_root: DirectoryIdentity,
        original_store: DirectoryIdentity,
    ) -> io::Result<Self> {
        let debt = Self {
            schema: SCHEMA.to_owned(),
            version: VERSION,
            repository: repository.to_owned(),
            transaction: transaction.to_owned(),
            retired_component: format!("{repository}.retired"),
            cache_root,
            original_store,
        };
        debt.validate()?;
        Ok(debt)
    }

    pub(crate) fn retired_component(&self) -> &str {
        &self.retired_component
    }

    fn validate(&self) -> io::Result<()> {
        self.cache_root.validate()?;
        self.original_store.validate()?;
        if self.schema != SCHEMA
            || self.version != VERSION
            || !is_hex(&self.repository, 64, 64)
            || !is_hex(&self.transaction, 32, 32)
            || self.retired_component != format!("{}.retired", self.repository)
            || !self.original_store.same_filesystem(&self.cache_root)
        {
            return Err(invalid_record("rotation debt identity is inconsistent"));
        }
        Ok(())
    }

    pub(crate) fn from_journal_payload(
        cache_root: &Path,
        repository: &str,
        bytes: &[u8],
    ) -> io::Result<Self> {
        let debt: Self = serde_json::from_slice(bytes).map_err(|error| {
            invalid_record(&format!("journal rotation debt is malformed: {error}"))
        })?;
        debt.validate()?;
        let root = open_cache_root(cache_root)?;
        let identity = identity_for_directory(&root)?;
        if let Some(error) =
            unproven_renumbered_record(&debt.cache_root, &identity, "journal rotation debt")
        {
            return Err(error);
        }
        if debt.repository != repository
            || !debt.cache_root.same_directory(&identity)
            || encode(&debt)? != bytes
        {
            return Err(invalid_record(
                "journal rotation debt does not match its repository or cache root",
            ));
        }
        Ok(debt)
    }

    fn record_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{RECORD_PREFIX}{repository}.json"))
    }

    fn scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{RECORD_PREFIX}{repository}{SCRATCH_SUFFIX}"))
    }

    fn tree_witness_component(&self) -> io::Result<CString> {
        component(&format!(
            "{RECORD_PREFIX}{}-{}.witness",
            self.repository, self.transaction
        ))
    }

    fn tree_witness_scratch_component(&self) -> io::Result<CString> {
        component(&format!(
            "{RECORD_PREFIX}{}-{}.witness{SCRATCH_SUFFIX}",
            self.repository, self.transaction
        ))
    }

    fn fresh_stage_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}"))
    }

    fn fresh_stage_intent_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.intent"))
    }

    fn fresh_stage_intent_scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.intent.scratch"))
    }

    fn fresh_stage_proof_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.proof"))
    }

    fn fresh_stage_proof_scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.proof.scratch"))
    }
}

/// A read-only classification. It is not authority to mutate any path.
/// Callers must hold the same per-repository preparation-cache lease from
/// classification through each operation, recheck pinned directory and file
/// identities immediately before mutation, and retain the debt on uncertainty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryStep {
    RenameOriginalStore,
    RemoveRetiredStore,
    CreateFreshStore,
    ClearCompletedDebt,
    Conflict,
}

/// Names that may contain an unfinished rotation. This is only bounded
/// discovery; each candidate must be re-opened and validated under its
/// repository lease before it can authorize recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebtInventory {
    pub(crate) repositories: Vec<String>,
    pub(crate) blocked_repositories: BTreeSet<String>,
    pub(crate) complete: bool,
    /// An unclassifiable control name might belong to any old legacy-retired
    /// tree, so the caller must withhold all legacy retired cleanup this pass.
    pub(crate) block_legacy_retired: bool,
}

impl DebtInventory {
    fn empty() -> Self {
        Self {
            repositories: Vec::new(),
            blocked_repositories: BTreeSet::new(),
            complete: true,
            block_legacy_retired: false,
        }
    }
}

/// Bounded, read-only signal used by ordinary broker open to notice a crash
/// between publishing rotation debt and requesting the cache-only worker.
/// `Unknown` is deliberately fail-closed: it wakes the existing recovery
/// path but never grants mutation authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebtProbe {
    NoDebt,
    Pending,
    Unknown,
}

pub(crate) fn probe(cache_root: &Path, max_entries: usize, deadline: Instant) -> DebtProbe {
    if Instant::now() >= deadline {
        return DebtProbe::Unknown;
    }
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // An absent cache directory under an observed, real parent cannot
            // contain a published witness. Missing or ambiguous ancestors can
            // mean an unavailable mount, so they remain Unknown and keep the
            // recovery request visible. This is a local path observation; it
            // does not prove that the original filesystem is still mounted.
            return match cache_root_absent_under_observed_parent(cache_root, deadline) {
                Ok(true) => DebtProbe::NoDebt,
                Ok(false) => DebtProbe::Unknown,
                Err(_) => DebtProbe::Unknown,
            };
        }
        Err(_) => return DebtProbe::Unknown,
        Ok(_) => {}
    }
    let inventory = match inventory(cache_root, max_entries, deadline) {
        Ok(inventory) => inventory,
        Err(_) => return DebtProbe::Unknown,
    };
    if !inventory.repositories.is_empty() || !inventory.blocked_repositories.is_empty() {
        DebtProbe::Pending
    } else if inventory.complete && !inventory.block_legacy_retired {
        DebtProbe::NoDebt
    } else {
        DebtProbe::Unknown
    }
}

#[cfg(test)]
thread_local! {
    static ROOT_PATH_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn root_path_walk_count() -> usize {
    ROOT_PATH_WALKS.get()
}

fn open_real_directory_chain(path: &Path, deadline: Instant) -> io::Result<File> {
    #[cfg(test)]
    ROOT_PATH_WALKS.set(ROOT_PATH_WALKS.get() + 1);
    let mut directory = open_directory(Path::new("/"))?;
    let mut saw_root = false;
    for component in path.components() {
        if Instant::now() >= deadline {
            return Err(deadline_error());
        }
        match component {
            Component::RootDir if !saw_root => saw_root = true,
            Component::Normal(name) if saw_root => {
                let name = CString::new(name.as_bytes())
                    .map_err(|_| invalid_record("cache parent path contains NUL"))?;
                directory = open_directory_at(directory.as_raw_fd(), &name)?;
            }
            _ => return Err(invalid_record("cache parent path is not canonical")),
        }
    }
    if !saw_root {
        return Err(invalid_record("cache parent path is not absolute"));
    }
    Ok(directory)
}

/// Return true only when the cache-root entry is absent under a pinned, real
/// parent directory. A missing or ambiguous ancestor is an error, not proof
/// that the cache is clear; in particular, a detached or unavailable mount
/// must keep recovery pending.
pub(crate) fn cache_root_absent_under_observed_parent(
    cache_root: &Path,
    deadline: Instant,
) -> io::Result<bool> {
    if Instant::now() >= deadline {
        return Err(deadline_error());
    }
    let parent = cache_root
        .parent()
        .ok_or_else(|| invalid_record("cache root has no parent directory"))?;
    let name = cache_root
        .file_name()
        .ok_or_else(|| invalid_record("cache root has no final component"))?;
    let parent = open_real_directory_chain(parent, deadline)?;
    let name = CString::new(name.as_bytes())
        .map_err(|_| invalid_record("cache root component contains NUL"))?;
    Ok(!entry_exists(parent.as_raw_fd(), &name)?)
}

/// Exact progress from one repository's debt recovery. Rotation recovery does
/// not guess bytes from paths; `bytes_reclaimed` remains zero unless a caller
/// has an independent measured count. Entry counts come from successful
/// unlink operations and are retained on interruption.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RecoveryProgress {
    pub(crate) found_debt: bool,
    pub(crate) complete: bool,
    pub(crate) bytes_reclaimed: u64,
    pub(crate) entries_reclaimed: usize,
}

#[derive(Debug)]
pub(crate) struct RecoveryError {
    pub(crate) source: io::Error,
    pub(crate) progress: RecoveryProgress,
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.source.fmt(formatter)
    }
}

impl std::error::Error for RecoveryError {}

/// A durable debt record together with the inode of the exact sidecar file
/// that was opened without following links.
#[derive(Debug, Clone)]
pub(crate) struct RetainedRotationDebt {
    pub(crate) debt: RotationDebt,
    marker: FileIdentity,
}

/// Exact in-tree witness that lets the pinned common deleter remove the
/// retired store while retaining the witness until the final unlink.
#[derive(Debug, Clone)]
pub(crate) struct RetiredTreeWitness {
    component: String,
    bytes: Vec<u8>,
    directory: DirectoryIdentity,
}

impl RetiredTreeWitness {
    pub(crate) fn component(&self) -> io::Result<&str> {
        Ok(&self.component)
    }

    pub(crate) fn validate_bytes(&self, actual: &[u8]) -> io::Result<()> {
        if actual == self.bytes {
            Ok(())
        } else {
            Err(invalid_record(
                "retired cache witness does not match its debt",
            ))
        }
    }

    pub(crate) fn matches_pinned_identity(
        &self,
        device: u64,
        inode: u64,
        filesystem_identity: &[u8],
    ) -> io::Result<bool> {
        Ok(self.directory.device == device
            && self.directory.inode == inode
            && self.directory.filesystem_id == encode_hex(filesystem_identity))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

/// Classify the only crash states that may be resumed automatically.
/// Callers must obtain all three identities with no-follow opens while holding
/// the repository's preparation-cache lease. `fresh_store_is_empty` must be
/// established with a bounded descriptor-relative check.
fn classify_recovery(
    debt: &RotationDebt,
    current_store: Option<&DirectoryIdentity>,
    retired_store: Option<&DirectoryIdentity>,
    fresh_store_is_empty: bool,
) -> RecoveryStep {
    let original_at_current =
        current_store.is_some_and(|identity| identity.same_directory(&debt.original_store));
    let original_at_retired =
        retired_store.is_some_and(|identity| identity.same_directory(&debt.original_store));
    let current_is_same_volume =
        current_store.is_none_or(|identity| identity.same_filesystem(&debt.cache_root));
    let retired_is_same_volume =
        retired_store.is_none_or(|identity| identity.same_filesystem(&debt.cache_root));

    if !current_is_same_volume || !retired_is_same_volume {
        return RecoveryStep::Conflict;
    }
    match (
        original_at_current,
        original_at_retired,
        current_store,
        retired_store,
    ) {
        (true, false, Some(_), None) => RecoveryStep::RenameOriginalStore,
        (false, true, None, Some(_)) => RecoveryStep::RemoveRetiredStore,
        (false, false, None, None) => RecoveryStep::CreateFreshStore,
        (false, false, Some(current), None)
            if fresh_store_is_empty && !current.same_directory(&debt.original_store) =>
        {
            RecoveryStep::ClearCompletedDebt
        }
        _ => RecoveryStep::Conflict,
    }
}

/// Recover one repository's rotation only after publishing or validating
/// its external journal row. The caller holds the same repository lease for
/// this whole function; every journal transaction finishes before filesystem
/// mutation starts.
#[cfg(test)]
pub(crate) fn recover_with_journal(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    deadline: Instant,
) -> Result<RecoveryProgress, RecoveryError> {
    recover_with_journal_and_root_guard(cache_root, resource_db, repository, deadline, || Ok(()))
}

/// The journal row's saved root identity is re-proven through the volume UUID
/// recorded for exactly that identity.
pub(crate) const ROOT_REPROOF_VOLUME_UUID: &str = "volume_uuid";
/// The journal row predates volume bindings; it is re-proven through the
/// random nonce of the parent root marker that names this cache root.
pub(crate) const ROOT_REPROOF_LEGACY_MARKER: &str = "legacy_root_marker_nonce";
/// Prefix of the stop reason when neither rule proves the same root.
pub(crate) const ROOT_REPROOF_REFUSED: &str = "root_volume_reproof_refused";

// Conditions a renumber re-proof can fail on. Each one is reported verbatim
// in the stop reason and counted under its own telemetry name.
const LIVE_VOLUME_UNKNOWN: &str = "the live volume UUID is unknown";
const ROOT_INODE_DIFFERS: &str = "the cache root inode differs";
const ROOT_VOLUME_DIFFERS: &str =
    "the volume UUID recorded for this root differs from the live volume";
const NO_ROOT_MARKER: &str = "no parent root marker names this cache root";
const MARKER_OTHER_COORDINATOR: &str = "the parent root marker names another coordinator database";
const MARKER_OTHER_SLOT: &str = "the parent root marker and the journal row were saved under different disk slots or filesystems";
const MARKER_SPLIT_FILESYSTEM: &str =
    "the parent directory and the cache root are on different filesystems";
const DEBT_VOLUME_DIFFERS: &str =
    "the volume UUID recorded for this debt differs from the live volume";
const UNPROVEN_RECORD: &str =
    "no recorded volume UUID or root marker proves that its saved device names this volume";
const BINDING_UNREADABLE: &str = "the recorded debt volume binding could not be read";
const PROOF_UNRECORDED: &str =
    "the volume proof could not be recorded durably before recovery mutates anything";
const SAVED_IDENTITY_MALFORMED: &str = "the saved cache-root identity is malformed";
const RECORD_KEY_UNPROVEN: &str =
    "a record names a device number that no recorded volume UUID binds to this volume";

/// A rotation debt pending across a device renumber is re-proven through
/// the volume UUID recorded for that debt when it was journaled.
pub(crate) const DEBT_REPROOF_VOLUME_UUID: &str = "volume_uuid";
/// The debt predates debt bindings; it is re-proven through the volume UUID
/// recorded for the journal root row's saved identity (`rotation_root_volume`).
pub(crate) const DEBT_REPROOF_ROOT_BINDING: &str = "root_volume_binding";
/// Prefix of the stop reason when no rule proves a renumbered debt.
pub(crate) const DEBT_REPROOF_REFUSED: &str = "debt_volume_reproof_refused";

/// What the parent root marker shows about a cache root, read through the
/// parent's own directory handle. The marker reader already requires the
/// marker to name the parent's path and live inode, so neither is repeated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RootMarkerEvidence {
    /// Identity the marker saved for the parent when it was written.
    saved_parent: DirectoryIdentity,
    /// The parent directory the marker was read through, now.
    live_parent: DirectoryIdentity,
    /// The host-resource database the marker binds the cache root to.
    coordinator_db_path: PathBuf,
}

/// Decide whether a journal row whose saved root identity differs from the
/// live root still names the same directory. `Ok` names the rule that proves
/// it; `Err` names the first condition that failed. Every condition is needed:
/// - the live volume UUID is known (otherwise the exact comparison stays);
/// - the inode is unchanged;
/// - no debt rows are pending (their payloads also name the old identity);
/// - and either the volume UUID recorded for this exact saved identity equals
///   the live one, or, for a row recorded before bindings existed, the parent
///   root marker, whose random nonce names this cache root, binds it to this
///   coordinator database and saved the same device number and filesystem ID
///   as the journal row, and the live parent shares the live root's
///   filesystem.
///
/// On macOS a device number and filesystem ID name a disk slot and a
/// filesystem type, not a mount epoch. The legacy rule therefore only shows
/// that the marker and the row were written while the drive had the same
/// slot; it fails closed when the drive had another slot between creating the
/// cache root and writing the row. It cannot tell apart a different volume
/// carrying a byte copy of this marker (same nonce, same inode numbers); only
/// reproducible cache contents are at stake there.
fn renumbered_root_decision(
    saved: &DirectoryIdentity,
    live: &DirectoryIdentity,
    debt_rows: i64,
    bound_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
    marker: Option<&RootMarkerEvidence>,
    coordinator_db: &Path,
) -> Result<&'static str, &'static str> {
    let Some(live_volume) = live_volume else {
        return Err(LIVE_VOLUME_UNKNOWN);
    };
    if saved.inode != live.inode {
        return Err(ROOT_INODE_DIFFERS);
    }
    if debt_rows != 0 {
        return Err("rotation debt rows are pending and name the old identity");
    }
    if let Some(bound) = bound_volume {
        return if crate::volume_identity::same_volume(
            Some(bound),
            saved.device,
            Some(live_volume),
            live.device,
        ) {
            Ok(ROOT_REPROOF_VOLUME_UUID)
        } else {
            Err(ROOT_VOLUME_DIFFERS)
        };
    }
    let Some(marker) = marker else {
        return Err(NO_ROOT_MARKER);
    };
    if marker.coordinator_db_path != coordinator_db {
        return Err(MARKER_OTHER_COORDINATOR);
    }
    if !marker.saved_parent.same_filesystem(saved) {
        return Err(MARKER_OTHER_SLOT);
    }
    if !marker.live_parent.same_filesystem(live) {
        return Err(MARKER_SPLIT_FILESYSTEM);
    }
    Ok(ROOT_REPROOF_LEGACY_MARKER)
}

/// A row whose saved identity equals the live root exactly: when a volume UUID
/// was recorded for it and the live UUID is known, they must be equal, because
/// on macOS a different disk mounted at the same slot can show the same device
/// number, filesystem ID and inode number. Without a recorded UUID, or with an
/// unknown live UUID, the exact identity match decides, as before.
fn exact_root_volume_decision(
    bound_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
) -> Result<(), &'static str> {
    match (bound_volume, live_volume) {
        (Some(bound), Some(live)) if bound != live => Err(ROOT_VOLUME_DIFFERS),
        _ => Ok(()),
    }
}

/// Read the parent root marker that names `cache_root` as its nonce child.
fn root_marker_evidence(cache_root: &Path) -> io::Result<Option<RootMarkerEvidence>> {
    let (Some(parent), Some(name)) = (cache_root.parent(), cache_root.file_name()) else {
        return Ok(None);
    };
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let directory = open_real_directory_chain(parent, deadline)?;
    let live_parent = identity_for_directory(&directory)?;
    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let Some(read) = read_component(directory.as_raw_fd(), &marker_name)? else {
        return Ok(None);
    };
    let marker = decode_preparation_cache_root_marker(&read.bytes, parent, &live_parent)?;
    let child = preparation_cache_child_component(&marker.nonce)?;
    if child.to_bytes() != name.as_bytes() {
        return Ok(None);
    }
    Ok(Some(RootMarkerEvidence {
        saved_parent: marker.root_identity,
        live_parent,
        coordinator_db_path: marker.coordinator_db_path,
    }))
}

/// The marker saves the canonical host-resource database path; resolve the
/// directory part the same way (the database file itself may not exist yet).
fn canonical_coordinator_path(resource_db: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(resource_db) {
        return canonical;
    }
    match (resource_db.parent(), resource_db.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map(|parent| parent.join(name))
            .unwrap_or_else(|_| resource_db.to_path_buf()),
        _ => resource_db.to_path_buf(),
    }
}

fn root_reproof_refusal(
    condition: &str,
    live_volume_identity: crate::volume_identity::VolumeIdentity,
) -> io::Error {
    crate::phase_telemetry::add("preparation_rotation_root_reproof_refused", Duration::ZERO);
    let detail = match live_volume_identity {
        crate::volume_identity::VolumeIdentity::Unknown(reason) => format!("{condition}: {reason}"),
        crate::volume_identity::VolumeIdentity::Known(_) => condition.to_owned(),
    };
    invalid_record(&format!(
        "preparation cache root identity differs from its durable journal \
         ({ROOT_REPROOF_REFUSED}: {detail})"
    ))
}

/// The journal root row names an older identity of the live cache root while
/// debt rows are still pending under it. Those rows, and every record of
/// their debts, keep naming the saved identity until each debt completes, so
/// the row is not rewritten; recovery addresses the journal through
/// `saved_bytes` once `prove_renumbered_debt_volume` proved the volume.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRenumberedRoot {
    saved_bytes: Vec<u8>,
    saved: DirectoryIdentity,
    /// Volume UUID recorded for exactly `saved_bytes`, if any.
    bound_volume: Option<[u8; 16]>,
}

/// Before the journal is read, re-prove a root row whose saved identity
/// names an old device number, and record the root's stable volume UUID. A
/// clean row is left to the journal's own reset; a matching row gains a
/// volume binding, or is refused when its recorded UUID names another volume.
/// A row with pending debt rows is returned for the debt-level re-proof
/// instead. A refused re-proof stops recovery, naming the failed condition.
fn reconcile_journal_root_volume(
    cache_root: &Path,
    resource_db: &Path,
    live: &DirectoryIdentity,
    live_bytes: &[u8],
) -> io::Result<Option<PendingRenumberedRoot>> {
    // A journal that cannot be read here is left to `load_record`, which
    // reports it exactly as before.
    let Ok(Some(state)) = super::rotation_journal::root_volume_state(resource_db, cache_root)
    else {
        return Ok(None);
    };
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let live_volume = live_volume_identity.uuid();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    if state.saved_identity == live_bytes {
        if let Err(condition) = exact_root_volume_decision(state.bound_volume, live_volume) {
            return Err(root_reproof_refusal(condition, live_volume_identity));
        }
        if let (Some(uuid), None) = (live_volume, state.bound_volume) {
            crate::warn_unrecorded(
                "record the preparation cache root volume",
                super::rotation_journal::bind_root_volume(
                    resource_db,
                    cache_root,
                    &state.saved_identity,
                    live_bytes,
                    uuid,
                    super::rotation_journal::ROOT_VOLUME_OBSERVED,
                    now_ms,
                ),
            );
        }
        return Ok(None);
    }
    if state.clean {
        return Ok(None);
    }
    let Ok(saved) = decode_directory_identity(&state.saved_identity) else {
        return Ok(None);
    };
    if state.debt_rows != 0 {
        return Ok(Some(PendingRenumberedRoot {
            saved_bytes: state.saved_identity,
            saved,
            bound_volume: state.bound_volume,
        }));
    }
    let marker = root_marker_evidence(cache_root).ok().flatten();
    match renumbered_root_decision(
        &saved,
        live,
        state.debt_rows,
        state.bound_volume,
        live_volume,
        marker.as_ref(),
        &canonical_coordinator_path(resource_db),
    ) {
        Ok(rule) => {
            let Some(uuid) = live_volume else {
                return Ok(None);
            };
            match super::rotation_journal::bind_root_volume(
                resource_db,
                cache_root,
                &state.saved_identity,
                live_bytes,
                uuid,
                rule,
                now_ms,
            ) {
                // The binding row records `rule` and when it was accepted.
                Ok(true) => crate::phase_telemetry::add(
                    "preparation_rotation_root_reproved",
                    Duration::ZERO,
                ),
                // The row moved on meanwhile: `load_record` judges what is there now.
                Ok(false) => {}
                Err(error) => crate::warn_unrecorded::<(), _>(
                    "re-prove the preparation cache root",
                    Err(error),
                ),
            }
            Ok(None)
        }
        Err(condition) => Err(root_reproof_refusal(condition, live_volume_identity)),
    }
}

/// Decide whether the records of a rotation debt, saved under the cache-root
/// identity `saved`, name the live root `live` after a device renumber. `Ok`
/// names the rule that proves it; `Err` names the first condition that
/// failed. Every condition is needed:
/// - the live volume UUID is known (otherwise the exact comparison stays);
/// - the cache-root inode is unchanged;
/// - and the volume UUID recorded for this debt when it was journaled equals
///   the live one (`volume_uuid`), or, for a debt journaled before debt
///   bindings existed, the volume UUID recorded for the journal root row's
///   saved identity does (`root_volume_binding`), or, with neither recorded,
///   the parent root marker rule of [`renumbered_root_decision`] holds
///   (`legacy_root_marker_nonce`, with that rule's documented limits).
///
/// A recorded UUID that differs refuses outright: an older rule is never
/// consulted past a binding that names another volume.
fn renumbered_debt_decision(
    saved: &DirectoryIdentity,
    live: &DirectoryIdentity,
    debt_volume: Option<[u8; 16]>,
    root_volume: Option<[u8; 16]>,
    live_volume: Option<[u8; 16]>,
    marker: Option<&RootMarkerEvidence>,
    coordinator_db: &Path,
) -> Result<&'static str, &'static str> {
    let Some(live_volume) = live_volume else {
        return Err(LIVE_VOLUME_UNKNOWN);
    };
    if saved.inode != live.inode {
        return Err(ROOT_INODE_DIFFERS);
    }
    if let Some(recorded) = debt_volume {
        return if recorded == live_volume {
            Ok(DEBT_REPROOF_VOLUME_UUID)
        } else {
            Err(DEBT_VOLUME_DIFFERS)
        };
    }
    match renumbered_root_decision(
        saved,
        live,
        0,
        root_volume,
        Some(live_volume),
        marker,
        coordinator_db,
    ) {
        Ok(ROOT_REPROOF_VOLUME_UUID) => Ok(DEBT_REPROOF_ROOT_BINDING),
        decided => decided,
    }
}

/// The telemetry counter for one debt re-proof refusal condition.
fn debt_refusal_counter(condition: &str) -> &'static str {
    match condition {
        LIVE_VOLUME_UNKNOWN => "preparation_rotation_debt_volume_refused_live_volume_unknown",
        ROOT_INODE_DIFFERS => "preparation_rotation_debt_volume_refused_inode_differs",
        DEBT_VOLUME_DIFFERS => "preparation_rotation_debt_volume_refused_debt_volume_differs",
        ROOT_VOLUME_DIFFERS => "preparation_rotation_debt_volume_refused_root_volume_differs",
        NO_ROOT_MARKER => "preparation_rotation_debt_volume_refused_no_root_marker",
        MARKER_OTHER_COORDINATOR => {
            "preparation_rotation_debt_volume_refused_marker_other_coordinator"
        }
        MARKER_OTHER_SLOT => "preparation_rotation_debt_volume_refused_marker_other_slot",
        MARKER_SPLIT_FILESYSTEM => {
            "preparation_rotation_debt_volume_refused_marker_split_filesystem"
        }
        UNPROVEN_RECORD => "preparation_rotation_debt_volume_refused_unproven_record",
        BINDING_UNREADABLE => "preparation_rotation_debt_volume_refused_binding_unreadable",
        PROOF_UNRECORDED => "preparation_rotation_debt_volume_refused_proof_unrecorded",
        SAVED_IDENTITY_MALFORMED => {
            "preparation_rotation_debt_volume_refused_saved_identity_malformed"
        }
        RECORD_KEY_UNPROVEN => "preparation_rotation_debt_volume_refused_record_key_unproven",
        _ => "preparation_rotation_debt_volume_refused_other",
    }
}

/// Count one debt re-proof refusal. Called only by the recovery entry point,
/// once per refused call.
fn count_debt_volume_refusal(condition: &'static str) {
    crate::phase_telemetry::add(
        "preparation_rotation_debt_volume_reproof_refused",
        Duration::ZERO,
    );
    crate::phase_telemetry::add(debt_refusal_counter(condition), Duration::ZERO);
}

/// The stop reason for a refused re-proof; an unknown live volume says why.
fn debt_reproof_refusal(
    condition: &'static str,
    live_volume_identity: Option<crate::volume_identity::VolumeIdentity>,
) -> io::Error {
    let detail = match live_volume_identity {
        Some(crate::volume_identity::VolumeIdentity::Unknown(reason)) => {
            format!("{condition}: {reason}")
        }
        _ => condition.to_owned(),
    };
    debt_volume_refusal(
        condition,
        format!(
            "preparation cache root identity differs from its durable journal \
             ({DEBT_REPROOF_REFUSED}: {detail})"
        ),
    )
}

/// A record whose saved cache-root identity differs from the live root only
/// in its filesystem key (same inode) was saved before a device renumber that
/// no proof covers in this recovery. Refuse it with the condition the proof
/// failed on, if one was attempted, instead of a generic mismatch, so the
/// stall says what would unblock it. Counting is left to the recovery entry
/// point, so diagnostic reads stay silent.
fn unproven_renumbered_record(
    recorded: &DirectoryIdentity,
    live: &DirectoryIdentity,
    record: &str,
) -> Option<io::Error> {
    if recorded.inode != live.inode || recorded.same_filesystem(live) {
        return None;
    }
    let condition = VOLUME_PROOF
        .with(|proof| proof.borrow().unproven)
        .unwrap_or(UNPROVEN_RECORD);
    Some(debt_volume_refusal(
        condition,
        format!(
            "{record} names this cache root under another device number \
             ({DEBT_REPROOF_REFUSED}: {condition})"
        ),
    ))
}

/// While a renumber proof is active, a record identity whose filesystem key
/// the proof does not cover, though its debt's is covered, was written under
/// a device number no recorded volume UUID binds (a second renumber whose
/// intermediate key record was lost). Refuse it with that reason instead of
/// a generic inconsistency.
fn unproven_record_key(
    recorded: &DirectoryIdentity,
    debt_root: &DirectoryIdentity,
    record: &str,
) -> Option<io::Error> {
    let active = VOLUME_PROOF.with(|proof| proof.borrow().renumbered.is_some());
    if !active || recorded.same_filesystem(debt_root) {
        return None;
    }
    Some(debt_volume_refusal(
        RECORD_KEY_UNPROVEN,
        format!(
            "{record} names the cache root's volume under another device number \
             ({DEBT_REPROOF_REFUSED}: {RECORD_KEY_UNPROVEN})"
        ),
    ))
}

/// The filesystem key a [`RenumberedVolume`] stores, as the journal keeps it.
fn filesystem_key_text(identity: &DirectoryIdentity) -> String {
    format!("{}:{}", identity.device, identity.filesystem_id)
}

fn parse_filesystem_key(text: &str) -> Option<(u64, String)> {
    let (device, filesystem_id) = text.split_once(':')?;
    let device = device.parse().ok()?;
    (is_hex(filesystem_id, 2, 128) && filesystem_id.len().is_multiple_of(2))
        .then(|| (device, filesystem_id.to_owned()))
}

/// Record the stable volume UUID of a debt just journaled under the live
/// cache-root identity `root`, so a later recovery can re-prove the debt's
/// records after a device renumber. Best effort: without a known UUID (any
/// platform but macOS) nothing is recorded and the exact comparison stays.
pub(crate) fn record_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root: &DirectoryIdentity,
) {
    let _span = crate::phase_telemetry::span("preparation_rotation_debt_volume_record");
    let Some(uuid) =
        crate::volume_identity::volume_identity(cache_root, root.device, root.inode).uuid()
    else {
        return;
    };
    bind_observed_debt_volume(resource_db, cache_root, repository, payload, root, uuid);
}

fn bind_observed_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root: &DirectoryIdentity,
    uuid: [u8; 16],
) {
    let Ok(root_bytes) = root.encode() else {
        return;
    };
    match super::rotation_journal::bind_debt_volume(
        resource_db,
        cache_root,
        repository,
        payload,
        &root_bytes,
        uuid,
        super::rotation_journal::ROOT_VOLUME_OBSERVED,
    ) {
        Ok(true) => {
            crate::phase_telemetry::add("preparation_rotation_debt_volume_recorded", Duration::ZERO)
        }
        Ok(false) => {}
        Err(error) => crate::warn_unrecorded::<(), _>(
            "record the preparation rotation debt volume",
            Err(error),
        ),
    }
}

/// The cache-root identity bytes a journal payload's debt saved.
fn payload_cache_root_bytes(payload: &[u8]) -> Option<Vec<u8>> {
    serde_json::from_slice::<RotationDebt>(payload)
        .ok()?
        .cache_root
        .encode()
        .ok()
}

/// Whether an in-cache record of `repository` (committed witness, its
/// scratch, stage intent or stage proof) saved the cache-root identity
/// `saved`. Read only; any unreadable record counts as not naming it.
fn in_cache_records_name(cache_root: &Path, repository: &str, saved: &[u8]) -> bool {
    let Ok(root) = open_cache_root(cache_root) else {
        return false;
    };
    let names_saved = |debt: &RotationDebt| {
        debt.cache_root
            .encode()
            .is_ok_and(|bytes| bytes.as_slice() == saved)
    };
    let read = |name: io::Result<CString>| -> Option<Vec<u8>> {
        read_component(root.as_raw_fd(), &name.ok()?)
            .ok()
            .flatten()
            .map(|file| file.bytes)
    };
    let witnesses = [
        read(RotationDebt::record_component(repository)),
        read(RotationDebt::scratch_component(repository)),
    ];
    if witnesses.iter().flatten().any(|bytes| {
        serde_json::from_slice::<RotationDebt>(bytes).is_ok_and(|debt| names_saved(&debt))
    }) {
        return true;
    }
    read(RotationDebt::fresh_stage_proof_component(repository)).is_some_and(|bytes| {
        serde_json::from_slice::<FreshStageProof>(&bytes)
            .is_ok_and(|proof| names_saved(&proof.debt))
    }) || read(RotationDebt::fresh_stage_intent_component(repository)).is_some_and(|bytes| {
        serde_json::from_slice::<FreshStageIntent>(&bytes)
            .is_ok_and(|intent| names_saved(&intent.debt))
    })
}

/// Establish, for one recovery call, whether `repository`'s rotation records
/// saved under an older identity of the live cache root still name it.
///
/// The saved identity comes from the journal root row when debt rows are
/// pending under an identity the live root no longer shows (`pending_root`):
/// then the proof is required, and a failed one stops recovery with
/// [`DEBT_REPROOF_REFUSED`] and the failed condition. Otherwise a proof is
/// attempted only when an in-cache record of this repository actually names
/// the saved identity of its debt binding (stage proofs can outlive a
/// completed journal row); a failed attempt sets nothing but its condition,
/// which [`unproven_renumbered_record`] reports if a record needs it. A
/// journaled debt whose identity matches the live root exactly is checked
/// against its recorded UUID (a different disk in the same slot can show the
/// same device number and inode) and gains an `observed` binding if it has
/// none. Nothing is counted as re-proven unless a proof is established.
fn prove_renumbered_debt_volume(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    live: &DirectoryIdentity,
    live_bytes: &[u8],
    pending_root: Option<&PendingRenumberedRoot>,
    payload: Option<&[u8]>,
) -> io::Result<VolumeProof> {
    let _span = crate::phase_telemetry::span("preparation_rotation_debt_volume_proof");
    let required = pending_root.is_some();
    let binding =
        match super::rotation_journal::debt_volume_binding(resource_db, cache_root, repository) {
            Ok(binding) => binding,
            // Never fall back to a weaker rule past a binding that might
            // have refused.
            Err(_) if required => {
                return Err(debt_reproof_refusal(BINDING_UNREADABLE, None));
            }
            Err(_) => None,
        }
        // A binding of an earlier debt of this repository says nothing
        // about the debt journaled now.
        .filter(|binding| payload.is_none_or(|payload| binding.names_payload(payload)));
    let (saved_bytes, root_volume) = match pending_root {
        Some(root) => (root.saved_bytes.clone(), root.bound_volume),
        None => {
            if let Some(payload) = payload {
                if payload_cache_root_bytes(payload).as_deref() == Some(live_bytes) {
                    exact_debt_volume(
                        cache_root,
                        resource_db,
                        repository,
                        live,
                        payload,
                        binding.as_ref(),
                    )?;
                }
                // A journaled debt naming another identity than an exactly
                // matching root row is refused by `from_journal_payload`.
                return Ok(VolumeProof::default());
            }
            let Some(binding) = binding.as_ref() else {
                return Ok(VolumeProof::default());
            };
            if binding.root_identity == live_bytes
                || !in_cache_records_name(cache_root, repository, &binding.root_identity)
            {
                return Ok(VolumeProof::default());
            }
            (binding.root_identity.clone(), None)
        }
    };
    let saved = match pending_root {
        Some(root) => root.saved.clone(),
        None => match decode_directory_identity(&saved_bytes) {
            Ok(saved) => saved,
            Err(_) => {
                return Ok(VolumeProof {
                    renumbered: None,
                    unproven: Some(SAVED_IDENTITY_MALFORMED),
                });
            }
        },
    };
    let debt_binding = binding
        .as_ref()
        .filter(|binding| binding.root_identity == saved_bytes);
    let debt_volume = debt_binding.map(|binding| binding.volume_uuid);
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let live_volume = live_volume_identity.uuid();
    let marker = if debt_volume.is_none() && root_volume.is_none() && live_volume.is_some() {
        root_marker_evidence(cache_root).ok().flatten()
    } else {
        None
    };
    let decided = renumbered_debt_decision(
        &saved,
        live,
        debt_volume,
        root_volume,
        live_volume,
        marker.as_ref(),
        &canonical_coordinator_path(resource_db),
    );
    let (rule, uuid) = match (decided, live_volume) {
        (Ok(rule), Some(uuid)) => (rule, uuid),
        (Err(condition), _) if required => {
            return Err(debt_reproof_refusal(condition, Some(live_volume_identity)));
        }
        (Err(condition), _) => {
            return Ok(VolumeProof {
                renumbered: None,
                unproven: Some(condition),
            });
        }
        // A decision never accepts without a live UUID.
        (Ok(_), None) => return Ok(VolumeProof::default()),
    };
    // Make what proved the volume durable before any record is acted on: the
    // root binding lets the root row move on once the last debt completes,
    // and the live key proves records written under it after another
    // renumber. Without them a later pass could not finish what this one
    // starts, so a failed write refuses here.
    let refuse_unrecorded = |required: bool| -> io::Result<VolumeProof> {
        if required {
            Err(debt_reproof_refusal(PROOF_UNRECORDED, None))
        } else {
            Ok(VolumeProof {
                renumbered: None,
                unproven: Some(PROOF_UNRECORDED),
            })
        }
    };
    if required && root_volume.is_none() {
        let bound = super::rotation_journal::bind_root_volume(
            resource_db,
            cache_root,
            &saved_bytes,
            &saved_bytes,
            uuid,
            rule,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as i64),
        );
        if !matches!(bound, Ok(true)) {
            return refuse_unrecorded(required);
        }
    }
    if !matches!(
        super::rotation_journal::record_volume_key(
            resource_db,
            cache_root,
            &filesystem_key_text(live),
            uuid,
        ),
        Ok(true)
    ) {
        return refuse_unrecorded(required);
    }
    if let (Some(payload), None) = (payload, debt_volume) {
        match super::rotation_journal::bind_debt_volume(
            resource_db,
            cache_root,
            repository,
            payload,
            &saved_bytes,
            uuid,
            rule,
        ) {
            Ok(true) => crate::phase_telemetry::add(
                "preparation_rotation_debt_volume_recorded",
                Duration::ZERO,
            ),
            Ok(false) => {}
            Err(error) => crate::warn_unrecorded::<(), _>(
                "record the preparation rotation debt volume",
                Err(error),
            ),
        }
    }
    // Report the rule that originally proved the volume: a binding written
    // after a root-binding or marker proof keeps that rule.
    let reported = match debt_binding {
        Some(binding) if binding.rule != super::rotation_journal::ROOT_VOLUME_OBSERVED => {
            binding.rule.as_str()
        }
        _ => rule,
    };
    crate::phase_telemetry::add("preparation_rotation_debt_volume_reproved", Duration::ZERO);
    crate::phase_telemetry::add(
        match reported {
            DEBT_REPROOF_VOLUME_UUID => "preparation_rotation_debt_volume_reproved_volume_uuid",
            DEBT_REPROOF_ROOT_BINDING => {
                "preparation_rotation_debt_volume_reproved_root_volume_binding"
            }
            _ => "preparation_rotation_debt_volume_reproved_legacy_root_marker_nonce",
        },
        Duration::ZERO,
    );
    // Keys an earlier re-proven recovery wrote records under, bound to this
    // same volume UUID. Unreadable keys only make the proof narrower.
    let volume = super::rotation_journal::volume_keys(resource_db, cache_root, uuid)
        .unwrap_or_default()
        .iter()
        .filter_map(|key| parse_filesystem_key(key))
        .fold(
            RenumberedVolume::new(&saved, live),
            RenumberedVolume::with_key,
        );
    Ok(VolumeProof {
        renumbered: Some(volume),
        unproven: None,
    })
}

/// A journaled debt whose saved cache-root identity equals the live one.
/// When a UUID was recorded for it and the live UUID is known, they must be
/// equal; otherwise the debt gains an `observed` binding, but only while the
/// journal root row is bound to the same live UUID (the root re-proof has
/// already refused a root row bound to another one), so a different disk in
/// the same slot never has its UUID recorded for this debt.
fn exact_debt_volume(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    live: &DirectoryIdentity,
    payload: &[u8],
    binding: Option<&super::rotation_journal::DebtVolumeBinding>,
) -> io::Result<()> {
    let live_volume_identity =
        crate::volume_identity::volume_identity(cache_root, live.device, live.inode);
    let Some(uuid) = live_volume_identity.uuid() else {
        return Ok(());
    };
    match binding {
        Some(binding) if binding.volume_uuid != uuid => {
            Err(debt_reproof_refusal(DEBT_VOLUME_DIFFERS, None))
        }
        Some(_) => Ok(()),
        None => {
            let root_bound = super::rotation_journal::root_volume_state(resource_db, cache_root)
                .ok()
                .flatten()
                .and_then(|state| state.bound_volume);
            if root_bound == Some(uuid) {
                bind_observed_debt_volume(resource_db, cache_root, repository, payload, live, uuid);
            }
            Ok(())
        }
    }
}

/// The root identity the journal holds this cache root's rows under, for a
/// caller that walks the journal before recovering each repository (the gc
/// cache sweep). Normally the live identity. When the journal root row names
/// an older identity of the same root directory (same inode, another
/// filesystem key) and debt rows are pending under it, those rows stay under
/// the saved identity until each debt completes, so the walk must use it.
/// This only routes the walk: it grants nothing, and each repository's
/// recovery re-proves the volume under its own lease before acting.
pub(crate) fn journal_root_identity_for_walk(
    resource_db: &Path,
    cache_root: &Path,
    live: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let live = live?;
    let Ok(Some(state)) = super::rotation_journal::root_volume_state(resource_db, cache_root)
    else {
        return Some(live.to_vec());
    };
    if state.saved_identity == live || state.debt_rows == 0 {
        return Some(live.to_vec());
    }
    match (
        decode_directory_identity(&state.saved_identity),
        decode_directory_identity(live),
    ) {
        (Ok(saved), Ok(live_identity))
            if saved.inode == live_identity.inode && !saved.same_filesystem(&live_identity) =>
        {
            Some(state.saved_identity)
        }
        _ => Some(live.to_vec()),
    }
}

/// Pre-check a journal payload before a walk takes the repository's lease.
/// Under the live root identity this is [`RotationDebt::from_journal_payload`].
/// Under a saved identity (see [`journal_root_identity_for_walk`]) the debt
/// must be well formed, belong to `repository` and name exactly that saved
/// identity; whether it still names the live root is decided by the
/// repository's recovery, which re-proves the volume. Never authority.
pub(crate) fn check_journal_payload_for_walk(
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    journal_root_identity: &[u8],
) -> io::Result<()> {
    let live = identity_for_directory(&open_cache_root(cache_root)?)?.encode()?;
    if live == journal_root_identity {
        return RotationDebt::from_journal_payload(cache_root, repository, payload).map(drop);
    }
    let debt: RotationDebt = serde_json::from_slice(payload)
        .map_err(|error| invalid_record(&format!("journal rotation debt is malformed: {error}")))?;
    debt.validate()?;
    if debt.repository != repository
        || debt.cache_root.encode()? != journal_root_identity
        || encode(&debt)? != payload
    {
        return Err(invalid_record(
            "journal rotation debt does not match its repository or saved cache root",
        ));
    }
    Ok(())
}

/// The retired-store name of `repository`'s committed in-cache rotation
/// record, for diagnostics only (labels and remaining-entry counts). The
/// record must be well formed, belong to `repository` and name this cache
/// root's inode; its filesystem key is not compared, because a renumbered
/// record that recovery will re-prove must not read as refused here. Never
/// authority for any mutation.
pub(crate) fn recorded_retired_component(
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<String>> {
    let root = open_cache_root(cache_root)?;
    let live = identity_for_directory(&root)?;
    let Some(file) = read_component(
        root.as_raw_fd(),
        &RotationDebt::record_component(repository)?,
    )?
    else {
        return Ok(None);
    };
    let debt: RotationDebt = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("rotation witness is malformed: {error}")))?;
    debt.validate()?;
    if debt.repository != repository
        || !debt.cache_root.same_inode(&live)
        || encode(&debt)? != file.bytes
    {
        return Err(invalid_record(
            "rotation witness does not match its location",
        ));
    }
    Ok(Some(debt.retired_component))
}

/// Recover one repository's rotation while revalidating the broker's captured
/// cache-root binding immediately before every recovery mutation. The caller
/// holds the repository-scoped preparation-cache lease for the full operation.
pub(crate) fn recover_with_journal_and_root_guard(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    deadline: Instant,
    validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let result = recover_with_journal_and_root_guard_inner(
        cache_root,
        resource_db,
        repository,
        deadline,
        validate_root,
    );
    // A debt re-proof refusal is counted here, once, under its condition;
    // the read paths that can construct one never count.
    if let Err(error) = &result
        && let Some(condition) = debt_volume_refusal_condition(&error.source)
    {
        count_debt_volume_refusal(condition);
    }
    result
}

fn recover_with_journal_and_root_guard_inner(
    cache_root: &Path,
    resource_db: &Path,
    repository: &str,
    deadline: Instant,
    mut validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let mut progress = RecoveryProgress::default();
    validate_root().map_err(|source| recovery_error(progress, source))?;
    if Instant::now() >= deadline {
        return Err(recovery_error(progress, deadline_error()));
    }
    let root_identity = match DirectoryIdentity::capture(cache_root) {
        Ok(identity) => identity,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            let root_is_absent = match cache_root_absent_under_observed_parent(cache_root, deadline)
            {
                Ok(absent) => absent,
                Err(source) => return Err(recovery_error(progress, source)),
            };
            if !root_is_absent {
                return Err(recovery_error(
                    progress,
                    invalid_record("cache root changed while verifying its absence"),
                ));
            }
            match super::rotation_journal::probe(resource_db, cache_root, None) {
                Ok(None) | Ok(Some(super::rotation_journal::JournalProbe::NoDebt)) => {
                    return Ok(RecoveryProgress {
                        complete: true,
                        ..RecoveryProgress::default()
                    });
                }
                Ok(Some(super::rotation_journal::JournalProbe::Pending))
                | Ok(Some(super::rotation_journal::JournalProbe::Unknown)) => {
                    return Err(recovery_error(
                        progress,
                        invalid_record(
                            "cache root is absent while durable rotation debt is pending",
                        ),
                    ));
                }
                Err(source) => return Err(recovery_error(progress, source)),
            }
        }
        Err(source) => return Err(recovery_error(progress, source)),
    };
    let root_identity_bytes = root_identity
        .encode()
        .map_err(|source| recovery_error(progress, source))?;
    validate_root().map_err(|source| recovery_error(progress, source))?;
    let pending_root = reconcile_journal_root_volume(
        cache_root,
        resource_db,
        &root_identity,
        &root_identity_bytes,
    )
    .map_err(|source| recovery_error(progress, source))?;
    // Debts pending across a device renumber stay journaled under the root
    // identity they were published with until each one completes.
    let journal_root_bytes = pending_root.as_ref().map_or_else(
        || root_identity_bytes.clone(),
        |root| root.saved_bytes.clone(),
    );

    let mut journal_record = super::rotation_journal::load_record(
        resource_db,
        cache_root,
        &journal_root_bytes,
        repository,
    )
    .map_err(|source| recovery_error(progress, source))?;
    let volume_proof = prove_renumbered_debt_volume(
        cache_root,
        resource_db,
        repository,
        &root_identity,
        &root_identity_bytes,
        pending_root.as_ref(),
        journal_record
            .as_ref()
            .map(|record| record.payload.as_slice()),
    )
    .map_err(|source| recovery_error(progress, source))?;
    // Every identity comparison below, down to the last mutation, accepts the
    // proven old filesystem key of this volume; the scope ends with the call.
    let renumbered_scope = RenumberedVolumeScope::enter(volume_proof);
    if journal_record.is_none() {
        let retained =
            read(cache_root, repository).map_err(|source| recovery_error(progress, source))?;
        let had_sidecar = retained.is_some();
        let debt = match retained {
            Some(retained) => Some(retained.debt),
            None => stage_transaction_debt(cache_root, repository)
                .map_err(|source| recovery_error(progress, source))?,
        };
        let Some(debt) = debt else {
            if has_uncommitted_scratch(cache_root, repository)
                .map_err(|source| recovery_error(progress, source))?
            {
                return Err(recovery_error(
                    progress,
                    invalid_record("unpublished rotation scratch has no durable journal row"),
                ));
            }
            return recover_inner_with_root_guard(
                cache_root,
                repository,
                deadline,
                false,
                &mut validate_root,
            );
        };
        let payload = encode(&debt).map_err(|source| recovery_error(progress, source))?;
        validate_root().map_err(|source| recovery_error(progress, source))?;
        if had_sidecar {
            super::rotation_journal::publish_legacy(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
            )
        } else {
            super::rotation_journal::publish(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
            )
        }
        .map_err(|source| recovery_error(progress, source))?;
        journal_record = super::rotation_journal::load_record(
            resource_db,
            cache_root,
            &journal_root_bytes,
            repository,
        )
        .map_err(|source| recovery_error(progress, source))?;
    }
    let journal_record = journal_record.ok_or_else(|| {
        recovery_error(progress, invalid_record("rotation journal row disappeared"))
    })?;
    let protocol_version = journal_record.protocol_version;
    let fresh_store_identity = journal_record.fresh_store_identity;
    let payload = journal_record.payload;
    let debt = RotationDebt::from_journal_payload(cache_root, repository, &payload)
        .map_err(|source| recovery_error(progress, source))?;

    let proof = match fresh_store_identity.as_deref() {
        Some(expected_identity) => {
            let root =
                open_cache_root(cache_root).map_err(|source| recovery_error(progress, source))?;
            let proof = read_fresh_stage_proof(&root, repository)
                .map_err(|source| recovery_error(progress, source))?
                .ok_or_else(|| {
                    recovery_error(
                        progress,
                        invalid_record("journaled fresh-store identity has no root proof"),
                    )
                })?;
            if proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?
                != expected_identity
            {
                return Err(recovery_error(
                    progress,
                    invalid_record("journaled fresh-store identity differs from its root proof"),
                ));
            }
            proof
                .validate(&debt)
                .map_err(|source| recovery_error(progress, source))?;
            validate_fresh_stage_state(&root, &proof)
                .map_err(|source| recovery_error(progress, source))?;
            proof
        }
        None => {
            let proof = ensure_fresh_stage_with_root_guard(
                cache_root,
                &debt,
                protocol_version == 2,
                &mut validate_root,
            )
            .map_err(|source| recovery_error(progress, source))?;
            let identity = proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?;
            validate_root().map_err(|source| recovery_error(progress, source))?;
            super::rotation_journal::record_fresh_store_identity(
                resource_db,
                cache_root,
                &journal_root_bytes,
                repository,
                &payload,
                &identity,
            )
            .map_err(|source| recovery_error(progress, source))?;
            proof
        }
    };

    let retained =
        read(cache_root, repository).map_err(|source| recovery_error(progress, source))?;
    if let Some(retained) = retained {
        if retained.debt != debt {
            return Err(recovery_error(
                progress,
                invalid_record("in-cache rotation witness differs from its journal row"),
            ));
        }
    } else if recovery_step(cache_root, &debt).map_err(|source| recovery_error(progress, source))?
        != RecoveryStep::ClearCompletedDebt
    {
        restore_from_journal_with_root_guard(cache_root, &debt, &mut validate_root)
            .map_err(|source| recovery_error(progress, source))?;
    }

    progress =
        recover_inner_with_root_guard(cache_root, repository, deadline, true, &mut validate_root)?;
    if progress.complete {
        progress.found_debt = true;
        if let Err(source) = validate_root() {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        if let Err(source) = super::rotation_journal::complete_verified(
            resource_db,
            cache_root,
            &journal_root_bytes,
            repository,
            &payload,
            &proof
                .fresh_store
                .encode()
                .map_err(|source| recovery_error(progress, source))?,
        ) {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        if let Err(source) =
            clear_fresh_stage_proof_with_root_guard(cache_root, &proof, &mut validate_root)
        {
            progress.complete = false;
            return Err(recovery_error(progress, source));
        }
        drop(renumbered_scope);
        // No record of this debt remains to re-prove.
        crate::warn_unrecorded(
            "retire the preparation rotation debt volume binding",
            super::rotation_journal::forget_debt_volume(
                resource_db,
                cache_root,
                repository,
                &payload,
            ),
        );
        if journal_root_bytes != root_identity_bytes {
            // The last debt under the saved identity may be done: let the
            // root row move on to the live identity now rather than on the
            // next pass. A refusal here is reported by that next pass.
            crate::warn_unrecorded(
                "move the preparation rotation journal root on",
                reconcile_journal_root_volume(
                    cache_root,
                    resource_db,
                    &root_identity,
                    &root_identity_bytes,
                ),
            );
        }
    }
    Ok(progress)
}

/// Detect an uncommitted witness scratch. Without the external journal row it
/// is deliberately not promoted, because recovery must not mutate a published
/// rotation that the host-state journal cannot rediscover after another crash.
pub(crate) fn has_uncommitted_scratch(cache_root: &Path, repository: &str) -> io::Result<bool> {
    let root = open_cache_root(cache_root)?;
    let name = RotationDebt::scratch_component(repository)?;
    Ok(read_component(root.as_raw_fd(), &name)?.is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_intent_scratch_component(repository)?,
        )?
        .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_proof_scratch_component(repository)?,
        )?
        .is_some())
}

/// Inspect the current and retired names with descriptor-relative no-follow
/// opens while the caller holds the per-repository preparation-cache lease.
///
/// This is classification only. A caller must finish any committed debt
/// before creating a store, running a command, or treating a storage-budget
/// refusal as permission to skip recovery. Mutations must revalidate the
/// pinned root and exact component identities immediately before acting.
pub(crate) fn recovery_step(cache_root: &Path, debt: &RotationDebt) -> io::Result<RecoveryStep> {
    debt.validate()?;
    let root = open_cache_root(cache_root)?;
    recovery_step_at(&root, debt)
}

/// Enumerate rotation witnesses and fixed retired-store names without
/// following entries. The listing is only a hint: `recover` opens and checks
/// every sidecar and tree again while holding the matching repository lease.
/// An incomplete inventory blocks legacy retired-tree cleanup for this pass,
/// because an unseen witness could own one of those trees.
pub(crate) fn inventory(
    cache_root: &Path,
    max_entries: usize,
    deadline: Instant,
) -> io::Result<DebtInventory> {
    if Instant::now() >= deadline {
        let mut inventory = DebtInventory::empty();
        inventory.complete = false;
        inventory.block_legacy_retired = true;
        return Ok(inventory);
    }
    let root = match open_cache_root(cache_root) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if cache_root_absent_under_observed_parent(cache_root, deadline)? {
                return Ok(DebtInventory::empty());
            }
            return Err(invalid_record(
                "preparation cache root changed while absence was being verified",
            ));
        }
        Err(error) => return Err(error),
    };
    let (names, complete) = directory_names(&root, max_entries, deadline)?;
    let mut repositories = BTreeSet::new();
    let mut inventory = DebtInventory {
        repositories: Vec::new(),
        blocked_repositories: BTreeSet::new(),
        complete,
        block_legacy_retired: !complete,
    };

    for name in names {
        if Instant::now() >= deadline {
            inventory.complete = false;
            inventory.block_legacy_retired = true;
            break;
        }
        let bytes = name.as_os_str().as_bytes();
        if let Some(rest) = bytes.strip_prefix(FRESH_STAGE_PREFIX.as_bytes()) {
            let Some(repository_bytes) = rest.get(..64) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            if !is_hex(repository, 64, 64) {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            }
            let suffix = &rest[64..];
            if suffix != b""
                && suffix != b".intent"
                && suffix != b".intent.scratch"
                && suffix != b".proof"
                && suffix != b".proof.scratch"
            {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
            }
            let repository = repository.to_owned();
            repositories.insert(repository.clone());
            inventory.blocked_repositories.insert(repository);
            continue;
        }
        if let Some(rest) = bytes.strip_prefix(RECORD_PREFIX.as_bytes()) {
            let Some(repository_bytes) = rest.get(..64) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            if !is_hex(repository, 64, 64) {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            }
            let repository = repository.to_owned();
            repositories.insert(repository.clone());
            inventory.blocked_repositories.insert(repository);
            let suffix = &rest[64..];
            if suffix != b".json" && suffix != SCRATCH_SUFFIX.as_bytes() {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
            }
            continue;
        }

        if let Some(repository_bytes) = bytes.strip_suffix(b".retired") {
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                continue;
            };
            if is_hex(repository, 64, 64) {
                repositories.insert(repository.to_owned());
                // A fixed retired tree without a validated sidecar is an
                // unresolved ownership state, never a legacy cleanup target.
                inventory.blocked_repositories.insert(repository.to_owned());
            }
        }
    }

    inventory.repositories = repositories.into_iter().collect();
    Ok(inventory)
}

/// Establish an inode-reuse-safe replacement before the old cache can move.
/// A durable root-level intent precedes the fixed staging directory; the
/// versioned proof binds the exact debt transaction to the staged directory.
/// Both records use no-follow, descriptor-relative, no-replace publication.
#[cfg(test)]
fn ensure_fresh_stage(
    cache_root: &Path,
    debt: &RotationDebt,
    allow_legacy_adoption: bool,
) -> io::Result<FreshStageProof> {
    ensure_fresh_stage_with_root_guard(cache_root, debt, allow_legacy_adoption, &mut || Ok(()))
}

fn ensure_fresh_stage_with_root_guard(
    cache_root: &Path,
    debt: &RotationDebt,
    allow_legacy_adoption: bool,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<FreshStageProof> {
    debt.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record(
            "cache root changed before stage preparation",
        ));
    }

    let stage_name = RotationDebt::fresh_stage_component(&debt.repository)?;
    let intent_name = RotationDebt::fresh_stage_intent_component(&debt.repository)?;
    let intent_scratch_name = RotationDebt::fresh_stage_intent_scratch_component(&debt.repository)?;
    let proof_name = RotationDebt::fresh_stage_proof_component(&debt.repository)?;
    let proof_scratch_name = RotationDebt::fresh_stage_proof_scratch_component(&debt.repository)?;

    if let Some(proof_file) = read_component(root.as_raw_fd(), &proof_name)? {
        let proof = decode_fresh_stage_proof(proof_file, debt)?;
        validate_fresh_stage_state(&root, &proof)?;
        if let Some(intent_file) = read_component(root.as_raw_fd(), &intent_name)? {
            let intent = decode_fresh_stage_intent(intent_file, debt)?;
            if intent.source != proof.source
                || intent.adopted_identity.as_ref().is_some_and(|id| {
                    proof.source != FreshStageSource::LegacyAdoption || id != &proof.fresh_store
                })
            {
                return Err(invalid_record("fresh-stage intent differs from its proof"));
            }
            validate_root()?;
            remove_control_file(
                &root,
                &intent_name,
                &serde_json::to_vec(&intent).map_err(|error| {
                    invalid_record(&format!("could not encode fresh-stage intent: {error}"))
                })?,
            )?;
        }
        if read_component(root.as_raw_fd(), &proof_scratch_name)?.is_some() {
            return Err(invalid_record(
                "fresh-stage proof has an unpublished scratch",
            ));
        }
        return Ok(proof);
    }

    if let Some(proof_scratch) = read_component(root.as_raw_fd(), &proof_scratch_name)? {
        let intent_file = read_component(root.as_raw_fd(), &intent_name)?
            .ok_or_else(|| invalid_record("fresh-stage proof scratch has no durable intent"))?;
        let intent = decode_fresh_stage_intent(intent_file, debt)?;
        validate_fresh_stage_source(&root, &intent)?;
        match intent.source {
            FreshStageSource::LegacyAdoption => {}
            FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal => {
                let stage = directory_identity_at(root.as_raw_fd(), &stage_name)?
                    .ok_or_else(|| invalid_record("fresh-stage proof scratch has no stage"))?;
                if !stage.same_filesystem(&debt.cache_root) {
                    return Err(invalid_record("fresh-stage proof scratch stage is foreign"));
                }
                let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                if !is_owned_cache_directory(&directory.metadata()?)
                    || !directory_is_empty(&directory)?
                {
                    return Err(invalid_record(
                        "fresh-stage proof scratch stage is not an empty private directory",
                    ));
                }
            }
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &proof_scratch_name, &proof_scratch)?;
        root.sync_all()?;
    }
    if let Some(intent_scratch) = read_component(root.as_raw_fd(), &intent_scratch_name)? {
        // Intent publication happens before stage creation. With no committed
        // intent or proof, this private partial record cannot authorize any
        // filesystem transition and may be removed only while the stage name
        // is still absent.
        if entry_exists(root.as_raw_fd(), &stage_name)?
            || entry_exists(root.as_raw_fd(), &intent_name)?
        {
            return Err(invalid_record(
                "fresh-stage intent scratch conflicts with a staged directory",
            ));
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &intent_scratch_name, &intent_scratch)?;
        root.sync_all()?;
    }

    let intent = match read_component(root.as_raw_fd(), &intent_name)? {
        Some(file) => decode_fresh_stage_intent(file, debt)?,
        None => {
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record(
                    "unowned fresh-stage directory has no durable intent",
                ));
            }
            let intent = select_fresh_stage_intent(&root, debt, allow_legacy_adoption)?;
            validate_fresh_stage_source(&root, &intent)?;
            let bytes = encode_fresh_stage_intent(&intent)?;
            validate_root()?;
            publish_control_file_with_root_guard(
                &root,
                &intent_name,
                &intent_scratch_name,
                &bytes,
                validate_root,
            )?;
            intent
        }
    };
    validate_fresh_stage_source(&root, &intent)?;

    let fresh_store = match (&intent.source, &intent.adopted_identity) {
        (FreshStageSource::LegacyAdoption, Some(identity)) => {
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record(
                    "legacy adopted cache conflicts with a staging directory",
                ));
            }
            identity.clone()
        }
        (FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal, None) => {
            let stage = match directory_identity_at(root.as_raw_fd(), &stage_name)? {
                Some(identity) => {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !is_owned_cache_directory(&directory.metadata()?)
                        || !directory_is_empty(&directory)?
                    {
                        return Err(invalid_record(
                            "staged replacement is not a private empty cache directory",
                        ));
                    }
                    identity
                }
                None => {
                    let mode = 0o700 as libc::mode_t;
                    validate_root()?;
                    // SAFETY: root is a live directory descriptor and stage_name is a
                    // validated single component. mkdirat cannot replace an entry.
                    if unsafe { libc::mkdirat(root.as_raw_fd(), stage_name.as_ptr(), mode) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    root.sync_all()?;
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !is_owned_cache_directory(&directory.metadata()?)
                        || !directory_is_empty(&directory)?
                    {
                        return Err(invalid_record(
                            "new staged replacement is not a private empty cache directory",
                        ));
                    }
                    identity_for_directory(&directory)?
                }
            };
            if stage.same_directory(&debt.original_store)
                || !stage.same_filesystem(&debt.cache_root)
            {
                return Err(invalid_record(
                    "staged replacement does not have a distinct recorded identity",
                ));
            }
            stage
        }
        _ => return Err(invalid_record("fresh-stage intent has an invalid source")),
    };

    validate_fresh_stage_source(&root, &intent)?;
    let proof = FreshStageProof::new(&intent, fresh_store)?;
    let proof_bytes = proof.encode()?;
    validate_root()?;
    publish_control_file_with_root_guard(
        &root,
        &proof_name,
        &proof_scratch_name,
        &proof_bytes,
        validate_root,
    )?;
    validate_fresh_stage_state(&root, &proof)?;
    if let Some(intent_file) = read_component(root.as_raw_fd(), &intent_name)? {
        let current = decode_fresh_stage_intent(intent_file, debt)?;
        if current != intent {
            return Err(invalid_record("fresh-stage intent changed before removal"));
        }
        validate_root()?;
        remove_control_file(&root, &intent_name, &encode_fresh_stage_intent(&intent)?)?;
    }
    Ok(proof)
}

fn select_fresh_stage_intent(
    root: &File,
    debt: &RotationDebt,
    allow_legacy_adoption: bool,
) -> io::Result<FreshStageIntent> {
    let current_name = component(&debt.repository)?;
    let retired_name = component(debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    let source = match (&current, &retired) {
        (Some(current), None)
            if current.same_directory(&debt.original_store)
                && current.same_filesystem(&debt.cache_root) =>
        {
            if allow_legacy_adoption && !has_exact_tree_witness(root, debt)? {
                return Err(invalid_record(
                    "legacy same-identity cache has no committed original-tree proof",
                ));
            }
            FreshStageSource::CanonicalOriginal
        }
        (None, Some(retired))
            if retired.same_directory(&debt.original_store)
                && retired.same_filesystem(&debt.cache_root) =>
        {
            FreshStageSource::RetiredOriginal
        }
        (Some(current), None)
            if allow_legacy_adoption
                && !current.same_directory(&debt.original_store)
                && current.same_filesystem(&debt.cache_root) =>
        {
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "legacy replacement cache is not an empty directory",
                ));
            }
            let intent = FreshStageIntent::new(
                debt,
                FreshStageSource::LegacyAdoption,
                Some(current.clone()),
            );
            intent.validate(debt)?;
            return Ok(intent);
        }
        _ => {
            return Err(invalid_record(
                "rotation state is ambiguous before fresh-stage intent",
            ));
        }
    };
    let intent = FreshStageIntent::new(debt, source, None);
    intent.validate(debt)?;
    Ok(intent)
}

fn has_exact_tree_witness(root: &File, debt: &RotationDebt) -> io::Result<bool> {
    let current_name = component(&debt.repository)?;
    let current = open_directory_at(root.as_raw_fd(), &current_name)?;
    let witness_name = debt.tree_witness_component()?;
    let expected = encode(debt)?;
    Ok(read_component(current.as_raw_fd(), &witness_name)?
        .is_some_and(|witness| witness.bytes == expected))
}

fn validate_fresh_stage_source(root: &File, intent: &FreshStageIntent) -> io::Result<()> {
    intent.validate(&intent.debt)?;
    let stage_name = RotationDebt::fresh_stage_component(&intent.debt.repository)?;
    let current_name = component(&intent.debt.repository)?;
    let retired_name = component(intent.debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    match (&intent.source, &intent.adopted_identity, current, retired) {
        (FreshStageSource::CanonicalOriginal, None, Some(current), None)
            if current.same_directory(&intent.debt.original_store) => {}
        (FreshStageSource::RetiredOriginal, None, None, Some(retired))
            if retired.same_directory(&intent.debt.original_store) => {}
        (FreshStageSource::LegacyAdoption, Some(expected), Some(current), None)
            if current.same_directory(expected) =>
        {
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "legacy replacement cache is no longer empty",
                ));
            }
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record("legacy replacement has an unexpected stage"));
            }
        }
        _ => {
            return Err(invalid_record(
                "fresh-stage predecessor changed before staging",
            ));
        }
    }
    Ok(())
}

fn validate_fresh_stage_state(root: &File, proof: &FreshStageProof) -> io::Result<()> {
    proof.validate(&proof.debt)?;
    let stage_name = RotationDebt::fresh_stage_component(&proof.debt.repository)?;
    let current_name = component(&proof.debt.repository)?;
    let retired_name = component(proof.debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    let stage = directory_identity_at(root.as_raw_fd(), &stage_name)?;
    match proof.source {
        FreshStageSource::LegacyAdoption => {
            if stage.is_some()
                || retired.is_some()
                || !current
                    .as_ref()
                    .is_some_and(|identity| identity.same_directory(&proof.fresh_store))
            {
                return Err(invalid_record(
                    "adopted fresh-store proof no longer matches",
                ));
            }
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record("adopted fresh store is no longer empty"));
            }
        }
        FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal => {
            match (current.as_ref(), retired.as_ref(), stage.as_ref()) {
                (Some(current), None, Some(stage))
                    if current.same_directory(&proof.debt.original_store)
                        && stage.same_directory(&proof.fresh_store) =>
                {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (None, Some(retired), Some(stage))
                    if retired.same_directory(&proof.debt.original_store)
                        && stage.same_directory(&proof.fresh_store) =>
                {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (None, None, Some(stage)) if stage.same_directory(&proof.fresh_store) => {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (Some(current), None, None) if current.same_directory(&proof.fresh_store) => {
                    let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("installed fresh cache is not empty"));
                    }
                }
                _ => {
                    return Err(invalid_record(
                        "staged fresh-store proof conflicts with paths",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn read_fresh_stage_intent(root: &File, repository: &str) -> io::Result<Option<FreshStageIntent>> {
    let name = RotationDebt::fresh_stage_intent_component(repository)?;
    read_component(root.as_raw_fd(), &name)?
        .map(|file| {
            let intent: FreshStageIntent =
                serde_json::from_slice(&file.bytes).map_err(|error| {
                    invalid_record(&format!("fresh-stage intent is malformed: {error}"))
                })?;
            intent.validate(&intent.debt)?;
            if encode_fresh_stage_intent(&intent)? != file.bytes {
                return Err(invalid_record("fresh-stage intent is not canonical"));
            }
            Ok(intent)
        })
        .transpose()
}

fn read_fresh_stage_proof(root: &File, repository: &str) -> io::Result<Option<FreshStageProof>> {
    let name = RotationDebt::fresh_stage_proof_component(repository)?;
    read_component(root.as_raw_fd(), &name)?
        .map(|file| {
            let proof: FreshStageProof = serde_json::from_slice(&file.bytes).map_err(|error| {
                invalid_record(&format!("fresh-stage proof is malformed: {error}"))
            })?;
            proof.validate(&proof.debt)?;
            if proof.encode()? != file.bytes {
                return Err(invalid_record("fresh-stage proof is not canonical"));
            }
            Ok(proof)
        })
        .transpose()
}

fn decode_fresh_stage_intent(
    file: ReadComponent,
    debt: &RotationDebt,
) -> io::Result<FreshStageIntent> {
    let intent: FreshStageIntent = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("fresh-stage intent is malformed: {error}")))?;
    intent.validate(debt)?;
    if encode_fresh_stage_intent(&intent)? != file.bytes {
        return Err(invalid_record("fresh-stage intent is not canonical"));
    }
    Ok(intent)
}

fn decode_fresh_stage_proof(
    file: ReadComponent,
    debt: &RotationDebt,
) -> io::Result<FreshStageProof> {
    let proof: FreshStageProof = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("fresh-stage proof is malformed: {error}")))?;
    proof.validate(debt)?;
    if proof.encode()? != file.bytes {
        return Err(invalid_record("fresh-stage proof is not canonical"));
    }
    Ok(proof)
}

fn encode_fresh_stage_intent(intent: &FreshStageIntent) -> io::Result<Vec<u8>> {
    intent.validate(&intent.debt)?;
    let bytes = serde_json::to_vec(intent).map_err(|error| {
        invalid_record(&format!("could not encode fresh-stage intent: {error}"))
    })?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("fresh-stage intent exceeds its size limit"));
    }
    Ok(bytes)
}

#[cfg(test)]
fn publish_control_file(
    root: &File,
    final_name: &CStr,
    scratch_name: &CStr,
    bytes: &[u8],
) -> io::Result<FileIdentity> {
    publish_control_file_with_root_guard(root, final_name, scratch_name, bytes, &mut || Ok(()))
}

fn publish_control_file_with_root_guard(
    root: &File,
    final_name: &CStr,
    scratch_name: &CStr,
    bytes: &[u8],
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<FileIdentity> {
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record(
            "fresh-stage control record exceeds its size limit",
        ));
    }
    if let Some(existing) = read_component(root.as_raw_fd(), final_name)? {
        if existing.bytes != bytes {
            return Err(invalid_record("fresh-stage control record already differs"));
        }
        return Ok(existing.identity);
    }
    if let Some(scratch) = read_component(root.as_raw_fd(), scratch_name)? {
        if scratch.bytes == bytes {
            ensure_component_identity(root.as_raw_fd(), scratch_name, scratch.identity)?;
        } else {
            validate_root()?;
            remove_scratch(root.as_raw_fd(), scratch_name, &scratch)?;
            root.sync_all()?;
            return Err(invalid_record("fresh-stage control scratch was incomplete"));
        }
    } else {
        validate_root()?;
        let mut scratch = create_regular_exclusive(root.as_raw_fd(), scratch_name)?;
        validate_root()?;
        scratch.write_all(bytes)?;
        scratch.sync_all()?;
        let metadata = scratch.metadata()?;
        if !is_private_owned_file(&metadata) || metadata.len() != bytes.len() as u64 {
            return Err(invalid_record("fresh-stage control scratch is invalid"));
        }
        drop(scratch);
    }
    let scratch = read_component(root.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("fresh-stage control scratch disappeared"))?;
    if scratch.bytes != bytes {
        return Err(invalid_record("fresh-stage control scratch changed"));
    }
    ensure_component_identity(root.as_raw_fd(), scratch_name, scratch.identity)?;
    root.sync_all()?;
    validate_root()?;
    rename_noreplace(root.as_raw_fd(), scratch_name, root.as_raw_fd(), final_name)?;
    root.sync_all()?;
    let published = read_component(root.as_raw_fd(), final_name)?
        .ok_or_else(|| invalid_record("fresh-stage control record disappeared"))?;
    if published.bytes != bytes || published.identity != scratch.identity {
        return Err(invalid_record("fresh-stage control record was replaced"));
    }
    Ok(published.identity)
}

fn remove_control_file(root: &File, name: &CStr, expected: &[u8]) -> io::Result<()> {
    let current = read_component(root.as_raw_fd(), name)?
        .ok_or_else(|| invalid_record("fresh-stage control record disappeared"))?;
    if current.bytes != expected {
        return Err(invalid_record("fresh-stage control record changed"));
    }
    ensure_component_identity(root.as_raw_fd(), name, current.identity)?;
    unlink_component(root.as_raw_fd(), name)?;
    root.sync_all()
}

fn clear_fresh_stage_proof_with_root_guard(
    cache_root: &Path,
    proof: &FreshStageProof,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    proof.validate(&proof.debt)?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&proof.debt.cache_root) {
        return Err(invalid_record(
            "cache root changed before stage-proof removal",
        ));
    }
    validate_fresh_stage_state(&root, proof)?;
    let stage_name = RotationDebt::fresh_stage_component(&proof.debt.repository)?;
    let intent_name = RotationDebt::fresh_stage_intent_component(&proof.debt.repository)?;
    let intent_scratch_name =
        RotationDebt::fresh_stage_intent_scratch_component(&proof.debt.repository)?;
    let proof_name = RotationDebt::fresh_stage_proof_component(&proof.debt.repository)?;
    let proof_scratch_name =
        RotationDebt::fresh_stage_proof_scratch_component(&proof.debt.repository)?;
    let current_name = component(&proof.debt.repository)?;
    let retired_name = component(proof.debt.retired_component())?;
    if entry_exists(root.as_raw_fd(), &stage_name)?
        || entry_exists(root.as_raw_fd(), &retired_name)?
        || entry_exists(root.as_raw_fd(), &intent_name)?
        || entry_exists(root.as_raw_fd(), &intent_scratch_name)?
        || entry_exists(root.as_raw_fd(), &proof_scratch_name)?
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::record_component(&proof.debt.repository)?,
        )?
        .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::scratch_component(&proof.debt.repository)?,
        )?
        .is_some()
    {
        return Err(invalid_record(
            "fresh-store proof is not ready for final removal",
        ));
    }
    let current = open_directory_at(root.as_raw_fd(), &current_name)?;
    let current_identity = identity_for_directory(&current)?;
    if !current_identity.same_directory(&proof.fresh_store) || !directory_is_empty(&current)? {
        return Err(invalid_record(
            "installed fresh cache changed before proof removal",
        ));
    }
    let proof_bytes = proof.encode()?;
    let existing = read_component(root.as_raw_fd(), &proof_name)?
        .ok_or_else(|| invalid_record("fresh-store proof disappeared before removal"))?;
    if existing.bytes != proof_bytes {
        return Err(invalid_record("fresh-store proof changed before removal"));
    }
    ensure_component_identity(root.as_raw_fd(), &proof_name, existing.identity)?;
    validate_root()?;
    unlink_component(root.as_raw_fd(), &proof_name)?;
    root.sync_all()
}

fn stage_transaction_debt(cache_root: &Path, repository: &str) -> io::Result<Option<RotationDebt>> {
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if read_component(
        root.as_raw_fd(),
        &RotationDebt::fresh_stage_intent_scratch_component(repository)?,
    )?
    .is_some()
        || read_component(
            root.as_raw_fd(),
            &RotationDebt::fresh_stage_proof_scratch_component(repository)?,
        )?
        .is_some()
    {
        return Err(invalid_record(
            "unpublished fresh-stage scratch has no durable journal row",
        ));
    }
    if let Some(proof) = read_fresh_stage_proof(&root, repository)? {
        if let Some(error) =
            unproven_renumbered_record(&proof.debt.cache_root, &root_identity, "fresh-stage proof")
        {
            return Err(error);
        }
        if !proof.debt.cache_root.same_directory(&root_identity)
            || proof.debt.repository != repository
        {
            return Err(invalid_record(
                "fresh-stage proof does not match its location",
            ));
        }
        validate_fresh_stage_state(&root, &proof)?;
        return Ok(Some(proof.debt));
    }
    if let Some(intent) = read_fresh_stage_intent(&root, repository)? {
        if let Some(error) = unproven_renumbered_record(
            &intent.debt.cache_root,
            &root_identity,
            "fresh-stage intent",
        ) {
            return Err(error);
        }
        if !intent.debt.cache_root.same_directory(&root_identity)
            || intent.debt.repository != repository
        {
            return Err(invalid_record(
                "fresh-stage intent does not match its location",
            ));
        }
        return Ok(Some(intent.debt));
    }
    let stage_name = RotationDebt::fresh_stage_component(repository)?;
    if entry_exists(root.as_raw_fd(), &stage_name)? {
        return Err(invalid_record(
            "unowned fresh-stage directory has no durable intent",
        ));
    }
    Ok(None)
}

/// Finish a committed rotation under the repository's existing exclusive
/// preparation-cache lease. This operation is deliberately cache-only and
/// does not consult current worktree liveness: the writer published the debt
/// before it could start any command that used the store.
#[cfg(test)]
pub(crate) fn recover(
    cache_root: &Path,
    repository: &str,
    deadline: Instant,
) -> Result<RecoveryProgress, RecoveryError> {
    recover_with_root_guard(cache_root, repository, deadline, || Ok(()))
}

#[cfg(test)]
pub(crate) fn recover_with_root_guard(
    cache_root: &Path,
    repository: &str,
    deadline: Instant,
    mut validate_root: impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    recover_inner_with_root_guard(cache_root, repository, deadline, false, &mut validate_root)
}

fn recover_inner_with_root_guard(
    cache_root: &Path,
    repository: &str,
    deadline: Instant,
    retain_fresh_proof_for_journal: bool,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> Result<RecoveryProgress, RecoveryError> {
    let mut progress = RecoveryProgress::default();
    if !is_hex(repository, 64, 64) {
        return Err(recovery_error(
            progress,
            invalid_record("repository identity is malformed"),
        ));
    }
    if Instant::now() >= deadline {
        return Err(recovery_error(progress, deadline_error()));
    }

    validate_root().map_err(|source| recovery_error(progress, source))?;
    let retained =
        match read_or_promote_scratch_with_root_guard(cache_root, repository, validate_root) {
            Ok(Some(retained)) => retained,
            Ok(None) => {
                match std::fs::symlink_metadata(cache_root) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        progress.complete = true;
                        return Ok(progress);
                    }
                    Err(error) => return Err(recovery_error(progress, error)),
                    Ok(_) => {}
                }
                if let Some(debt) = stage_transaction_debt(cache_root, repository)
                    .map_err(|source| recovery_error(progress, source))?
                {
                    let root = open_cache_root(cache_root)
                        .map_err(|source| recovery_error(progress, source))?;
                    let proof = read_fresh_stage_proof(&root, repository)
                        .map_err(|source| recovery_error(progress, source))?;
                    if let Some(proof) = proof {
                        validate_fresh_stage_state(&root, &proof)
                            .map_err(|source| recovery_error(progress, source))?;
                        let step = recovery_step_at(&root, &debt)
                            .map_err(|source| recovery_error(progress, source))?;
                        if step == RecoveryStep::ClearCompletedDebt {
                            progress.found_debt = true;
                            progress.complete = true;
                            if !retain_fresh_proof_for_journal {
                                clear_fresh_stage_proof_with_root_guard(
                                    cache_root,
                                    &proof,
                                    validate_root,
                                )
                                .map_err(|source| recovery_error(progress, source))?;
                            }
                            return Ok(progress);
                        }
                    }
                    ensure_fresh_stage_with_root_guard(cache_root, &debt, true, validate_root)
                        .map_err(|source| recovery_error(progress, source))?;
                    restore_from_journal_with_root_guard(cache_root, &debt, validate_root)
                        .map_err(|source| recovery_error(progress, source))?
                } else {
                    if has_fixed_retired_store(cache_root, repository)
                        .map_err(|source| recovery_error(progress, source))?
                    {
                        return Err(recovery_error(
                            progress,
                            invalid_record("fixed retired cache has no valid rotation witness"),
                        ));
                    }
                    progress.complete = true;
                    return Ok(progress);
                }
            }
            Err(source) => return Err(recovery_error(progress, source)),
        };
    progress.found_debt = true;
    let fresh_proof =
        ensure_fresh_stage_with_root_guard(cache_root, &retained.debt, true, validate_root)
            .map_err(|source| recovery_error(progress, source))?;

    // A valid transition takes at most four steps. The larger hard bound also
    // makes unexpected state oscillation fail closed without an unbounded
    // loop while the caller holds a host resource lease.
    for _ in 0..8 {
        if Instant::now() >= deadline {
            return Err(recovery_error(progress, deadline_error()));
        }
        let step = recovery_step(cache_root, &retained.debt)
            .map_err(|source| recovery_error(progress, source))?;
        match step {
            RecoveryStep::RenameOriginalStore => {
                retire_original_store_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?
            }
            RecoveryStep::RemoveRetiredStore => {
                let witness = prepare_retired_store_removal_with_root_guard(
                    cache_root,
                    &retained,
                    validate_root,
                )
                .map_err(|source| recovery_error(progress, source))?;
                let retired_path = cache_root.join(retained.debt.retired_component());
                let pinned = crate::gc::PinnedTreeRemoval::open(&retired_path)
                    .map_err(|source| recovery_error(progress, source))?;
                let identity = pinned
                    .object_identity()
                    .map_err(|source| recovery_error(progress, source))?;
                let filesystem_identity = pinned
                    .filesystem_identity()
                    .map_err(|source| recovery_error(progress, source))?;
                let matches = witness
                    .matches_pinned_identity(identity.device, identity.inode, &filesystem_identity)
                    .map_err(|source| recovery_error(progress, source))?;
                if !matches {
                    return Err(recovery_error(
                        progress,
                        invalid_record("pinned retired cache does not match its debt witness"),
                    ));
                }
                let witness_name = witness
                    .component()
                    .map_err(|source| recovery_error(progress, source))?
                    .to_owned();
                validate_root().map_err(|source| recovery_error(progress, source))?;
                let root_guard = std::cell::RefCell::new(&mut *validate_root);
                match pinned.remove_verified_witness_with_progress_and_guard_refusing_special_nodes(
                    &witness_name,
                    Some(deadline),
                    |bytes| {
                        let mut validate = root_guard.borrow_mut();
                        validate()?;
                        witness.validate_bytes(bytes)
                    },
                    || {
                        let mut validate = root_guard.borrow_mut();
                        validate()
                    },
                ) {
                    Ok((crate::gc::TreeRemoval::Complete, entries)) => {
                        progress.entries_reclaimed =
                            progress.entries_reclaimed.saturating_add(entries);
                    }
                    Ok((crate::gc::TreeRemoval::Interrupted, entries)) => {
                        progress.entries_reclaimed =
                            progress.entries_reclaimed.saturating_add(entries);
                        return Err(recovery_error(progress, deadline_error()));
                    }
                    Err(error) => {
                        progress.entries_reclaimed = progress
                            .entries_reclaimed
                            .saturating_add(error.entries_reclaimed);
                        return Err(recovery_error(progress, error.source));
                    }
                }
            }
            RecoveryStep::CreateFreshStore => {
                create_fresh_store_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?;
            }
            RecoveryStep::ClearCompletedDebt => {
                clear_completed_with_root_guard(cache_root, &retained, validate_root)
                    .map_err(|source| recovery_error(progress, source))?;
                progress.complete = true;
                if !retain_fresh_proof_for_journal {
                    clear_fresh_stage_proof_with_root_guard(
                        cache_root,
                        &fresh_proof,
                        validate_root,
                    )
                    .map_err(|source| recovery_error(progress, source))?;
                }
                return Ok(progress);
            }
            RecoveryStep::Conflict => {
                return Err(recovery_error(
                    progress,
                    invalid_record("rotation debt conflicts with current cache state"),
                ));
            }
        }
    }
    Err(recovery_error(
        progress,
        invalid_record("rotation recovery exceeded its transition limit"),
    ))
}

fn recovery_error(progress: RecoveryProgress, source: io::Error) -> RecoveryError {
    RecoveryError { source, progress }
}

fn deadline_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "preparation-cache rotation recovery deadline elapsed",
    )
}

/// Publish the in-tree removal witness and atomically move the exact original
/// cache to its retired name. The durable sidecar must already have been
/// published, and the caller must hold the repository-scoped cache lease.
///
/// A crash before the rename leaves the original store and sidecar intact. A
/// crash after the rename leaves the same witness inside the retired tree, so
/// retry can verify the original inode before handing it to the common pinned
/// deleter.
#[cfg(test)]
pub(crate) fn retire_original_store(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
) -> io::Result<()> {
    retire_original_store_with_root_guard(cache_root, retained, &mut || Ok(()))
}

fn retire_original_store_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    if recovery_step(cache_root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record("original cache is not ready to be retired"));
    }
    let witness = prepare_tree_witness(cache_root, retained, validate_root)?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record("original cache is not ready to be retired"));
    }

    let current_name = component(&retained.debt.repository)?;
    let retired_name = component(&retained.debt.retired_component)?;
    let current_directory = open_directory_at(root.as_raw_fd(), &current_name)?;
    let current_identity = identity_for_directory(&current_directory)?;
    if !current_identity.same_directory(&retained.debt.original_store)
        || !current_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "original cache identity changed before retirement",
        ));
    }
    verify_tree_witness(&current_directory, retained, &witness)?;
    let named_identity = directory_identity_at(root.as_raw_fd(), &current_name)?
        .ok_or_else(|| invalid_record("original cache disappeared before retirement"))?;
    if !named_identity.same_directory(&current_identity) {
        return Err(invalid_record(
            "original cache name changed before retirement",
        ));
    }
    if entry_exists(root.as_raw_fd(), &retired_name)? {
        return Err(invalid_record("retired cache path already exists"));
    }
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::RenameOriginalStore {
        return Err(invalid_record(
            "rotation state changed before cache retirement",
        ));
    }
    let final_source = directory_identity_at(root.as_raw_fd(), &current_name)?
        .ok_or_else(|| invalid_record("original cache disappeared before retirement"))?;
    if !final_source.same_directory(&current_identity) {
        return Err(invalid_record(
            "original cache name changed before retirement",
        ));
    }
    verify_tree_witness(&current_directory, retained, &witness)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &current_name,
        root.as_raw_fd(),
        &retired_name,
    )?;
    root.sync_all()?;

    let moved = open_directory_at(root.as_raw_fd(), &retired_name)?;
    let moved_identity = identity_for_directory(&moved)?;
    if !moved_identity.same_directory(&retained.debt.original_store)
        || !moved_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "retired cache identity changed after rename",
        ));
    }
    verify_tree_witness(&moved, retained, &witness)
}

/// Ensure the exact in-tree witness is ready for `PinnedTreeRemoval` and
/// return the identity and bytes that the common deleter must verify.
///
/// If a previous deletion removed the witness but crashed before removing the
/// now-empty retired directory, this restores the witness only after a
/// descriptor-relative emptiness check and exact root/filesystem validation.
/// A missing witness in a nonempty retired tree is ambiguous and is refused.
#[cfg(test)]
pub(crate) fn prepare_retired_store_removal(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
) -> io::Result<RetiredTreeWitness> {
    prepare_retired_store_removal_with_root_guard(cache_root, retained, &mut || Ok(()))
}

fn prepare_retired_store_removal_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetiredTreeWitness> {
    validate_root()?;
    if recovery_step(cache_root, &retained.debt)? != RecoveryStep::RemoveRetiredStore {
        return Err(invalid_record(
            "no retired cache store is ready for removal",
        ));
    }
    prepare_tree_witness(cache_root, retained, validate_root)
}

/// Create the replacement cache directory only after the original retired
/// store is absent. The caller must keep the repository-scoped lease through
/// the creation and subsequent debt clearing.
#[cfg(test)]
pub(crate) fn create_fresh_store(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
) -> io::Result<DirectoryIdentity> {
    create_fresh_store_with_root_guard(cache_root, retained, &mut || Ok(()))
}

fn create_fresh_store_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<DirectoryIdentity> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::CreateFreshStore {
        return Err(invalid_record(
            "rotation is not ready for a fresh cache store",
        ));
    }
    let proof = read_fresh_stage_proof(&root, &retained.debt.repository)?
        .ok_or_else(|| invalid_record("fresh replacement has no durable stage proof"))?;
    validate_fresh_stage_state(&root, &proof)?;
    let stage_name = RotationDebt::fresh_stage_component(&retained.debt.repository)?;
    let current_name = component(&retained.debt.repository)?;
    let retired_name = component(retained.debt.retired_component())?;
    if entry_exists(root.as_raw_fd(), &current_name)?
        || entry_exists(root.as_raw_fd(), &retired_name)?
    {
        return Err(invalid_record(
            "fresh replacement paths changed before installation",
        ));
    }
    let stage = open_directory_at(root.as_raw_fd(), &stage_name)?;
    let stage_identity = identity_for_directory(&stage)?;
    if !stage_identity.same_directory(&proof.fresh_store)
        || !stage_identity.same_filesystem(&retained.debt.cache_root)
        || !directory_is_empty(&stage)?
    {
        return Err(invalid_record(
            "staged replacement changed before installation",
        ));
    }
    validate_fresh_stage_state(&root, &proof)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &stage_name,
        root.as_raw_fd(),
        &current_name,
    )?;
    root.sync_all()?;

    let fresh = open_directory_at(root.as_raw_fd(), &current_name)?;
    let identity = identity_for_directory(&fresh)?;
    if !identity.same_directory(&proof.fresh_store)
        || !identity.same_filesystem(&retained.debt.cache_root)
        || !directory_is_empty(&fresh)?
        || entry_exists(root.as_raw_fd(), &stage_name)?
    {
        return Err(invalid_record(
            "installed cache store does not match its staged identity",
        ));
    }
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt {
        return Err(invalid_record(
            "fresh cache store changed before debt clearing",
        ));
    }
    Ok(identity)
}

fn recovery_step_at(root: &File, debt: &RotationDebt) -> io::Result<RecoveryStep> {
    debt.validate()?;
    let root_identity = identity_for_directory(root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record(
            "cache root changed during rotation recovery",
        ));
    }
    let current_name = component(&debt.repository)?;
    let retired_name = component(&debt.retired_component)?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    if let Some(proof) = read_fresh_stage_proof(root, &debt.repository)? {
        validate_fresh_stage_state(root, &proof)?;
        if current
            .as_ref()
            .is_some_and(|identity| identity.same_directory(&proof.fresh_store))
            && retired.is_none()
        {
            return Ok(RecoveryStep::ClearCompletedDebt);
        }
        if current.is_none()
            && retired.is_none()
            && directory_identity_at(
                root.as_raw_fd(),
                &RotationDebt::fresh_stage_component(&debt.repository)?,
            )?
            .is_some()
        {
            return Ok(RecoveryStep::CreateFreshStore);
        }
    }
    let fresh_empty = match (&current, &retired) {
        (Some(identity), None)
            if !identity.same_directory(&debt.original_store)
                && identity.same_filesystem(&debt.cache_root) =>
        {
            directory_is_empty_at(root.as_raw_fd(), &current_name)?
        }
        _ => false,
    };
    Ok(classify_recovery(
        debt,
        current.as_ref(),
        retired.as_ref(),
        fresh_empty,
    ))
}

fn prepare_tree_witness(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetiredTreeWitness> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    verify_retained_sidecar(&root, retained)?;
    let step = recovery_step_at(&root, &retained.debt)?;
    let (store_name, is_original_at_current) = match step {
        RecoveryStep::RenameOriginalStore => (component(&retained.debt.repository)?, true),
        RecoveryStep::RemoveRetiredStore => (component(&retained.debt.retired_component)?, false),
        _ => return Err(invalid_record("rotation has no removable original tree")),
    };
    let directory = open_directory_at(root.as_raw_fd(), &store_name)?;
    let directory_identity = identity_for_directory(&directory)?;
    if !directory_identity.same_directory(&retained.debt.original_store)
        || !directory_identity.same_filesystem(&retained.debt.cache_root)
    {
        return Err(invalid_record(
            "rotation tree identity changed before witness setup",
        ));
    }

    let witness_name = retained.debt.tree_witness_component()?;
    let scratch_name = retained.debt.tree_witness_scratch_component()?;
    let bytes = encode(&retained.debt)?;
    let witness = read_component(directory.as_raw_fd(), &witness_name)?;
    let scratch = read_component(directory.as_raw_fd(), &scratch_name)?;

    if let Some(witness) = witness {
        if scratch.is_some() || witness.bytes != bytes {
            return Err(invalid_record(
                "retired cache has an ambiguous or mismatched debt witness",
            ));
        }
    } else {
        let scratch = match scratch {
            Some(scratch) => {
                if !is_original_at_current
                    && !directory_contains_only(&directory, Some(&scratch_name))?
                {
                    return Err(invalid_record(
                        "missing retired-tree witness is not the only remaining entry",
                    ));
                }
                if scratch.bytes != bytes {
                    verify_named_rotation_tree(
                        &root,
                        retained,
                        step,
                        &store_name,
                        &directory_identity,
                    )?;
                    validate_root()?;
                    remove_scratch(directory.as_raw_fd(), &scratch_name, &scratch)?;
                    directory.sync_all()?;
                    None
                } else {
                    Some(scratch)
                }
            }
            None => None,
        };

        if let Some(scratch) = scratch {
            promote_tree_witness(
                TreeWitnessTarget {
                    root: &root,
                    retained,
                    step,
                    store_name: &store_name,
                    directory: &directory,
                    directory_identity: &directory_identity,
                },
                &scratch_name,
                &witness_name,
                &bytes,
                &scratch,
                validate_root,
            )?;
        } else {
            if !is_original_at_current && !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "missing witness in a nonempty retired cache tree",
                ));
            }
            publish_tree_witness(
                TreeWitnessTarget {
                    root: &root,
                    retained,
                    step,
                    store_name: &store_name,
                    directory: &directory,
                    directory_identity: &directory_identity,
                },
                &scratch_name,
                &witness_name,
                &bytes,
                validate_root,
            )?;
        }
    }

    verify_named_rotation_tree(&root, retained, step, &store_name, &directory_identity)?;
    let final_witness = read_component(directory.as_raw_fd(), &witness_name)?
        .ok_or_else(|| invalid_record("retired cache debt witness disappeared"))?;
    if final_witness.bytes != bytes
        || read_component(directory.as_raw_fd(), &scratch_name)?.is_some()
    {
        return Err(invalid_record("retired cache debt witness changed"));
    }
    Ok(RetiredTreeWitness {
        component: witness_name
            .to_str()
            .map_err(|_| invalid_record("witness component is not UTF-8"))?
            .to_owned(),
        bytes,
        directory: directory_identity,
    })
}

#[derive(Clone, Copy)]
struct TreeWitnessTarget<'a> {
    root: &'a File,
    retained: &'a RetainedRotationDebt,
    step: RecoveryStep,
    store_name: &'a CStr,
    directory: &'a File,
    directory_identity: &'a DirectoryIdentity,
}

fn publish_tree_witness(
    target: TreeWitnessTarget<'_>,
    scratch_name: &CStr,
    witness_name: &CStr,
    bytes: &[u8],
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let TreeWitnessTarget {
        root,
        retained,
        step,
        store_name,
        directory,
        directory_identity,
    } = target;
    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    validate_root()?;
    let mut scratch = create_regular_exclusive(directory.as_raw_fd(), scratch_name)?;
    validate_root()?;
    scratch.write_all(bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !is_private_owned_file(&metadata) || metadata.len() != bytes.len() as u64 {
        return Err(invalid_record(
            "new retired-tree witness scratch is invalid",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);

    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    let checked = read_component(directory.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("retired-tree witness scratch disappeared"))?;
    if checked.identity != identity || checked.bytes != bytes {
        return Err(invalid_record("retired-tree witness scratch changed"));
    }
    ensure_component_identity(directory.as_raw_fd(), scratch_name, identity)?;
    directory.sync_all()?;
    validate_root()?;
    rename_noreplace(
        directory.as_raw_fd(),
        scratch_name,
        directory.as_raw_fd(),
        witness_name,
    )?;
    directory.sync_all()?;
    verify_tree_witness_bytes(directory, witness_name, bytes)
}

fn promote_tree_witness(
    target: TreeWitnessTarget<'_>,
    scratch_name: &CStr,
    witness_name: &CStr,
    bytes: &[u8],
    expected: &ReadComponent,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let TreeWitnessTarget {
        root,
        retained,
        step,
        store_name,
        directory,
        directory_identity,
    } = target;
    verify_named_rotation_tree(root, retained, step, store_name, directory_identity)?;
    let scratch = read_component(directory.as_raw_fd(), scratch_name)?
        .ok_or_else(|| invalid_record("retired-tree witness scratch disappeared"))?;
    if scratch.identity != expected.identity || scratch.bytes != bytes {
        return Err(invalid_record("retired-tree witness scratch is ambiguous"));
    }
    ensure_component_identity(directory.as_raw_fd(), scratch_name, scratch.identity)?;
    directory.sync_all()?;
    validate_root()?;
    rename_noreplace(
        directory.as_raw_fd(),
        scratch_name,
        directory.as_raw_fd(),
        witness_name,
    )?;
    directory.sync_all()?;
    verify_tree_witness_bytes(directory, witness_name, bytes)
}

fn verify_tree_witness(
    directory: &File,
    retained: &RetainedRotationDebt,
    expected: &RetiredTreeWitness,
) -> io::Result<()> {
    let name = retained.debt.tree_witness_component()?;
    if expected.component.as_bytes() != name.to_bytes()
        || !expected
            .directory
            .same_directory(&retained.debt.original_store)
    {
        return Err(invalid_record(
            "retired-tree witness binding is inconsistent",
        ));
    }
    verify_tree_witness_bytes(directory, &name, &expected.bytes)
}

fn verify_tree_witness_bytes(directory: &File, name: &CStr, expected: &[u8]) -> io::Result<()> {
    let file = read_component(directory.as_raw_fd(), name)?
        .ok_or_else(|| invalid_record("retired-tree witness disappeared"))?;
    if file.bytes != expected {
        return Err(invalid_record("retired-tree witness payload changed"));
    }
    Ok(())
}

fn verify_retained_sidecar(root: &File, retained: &RetainedRotationDebt) -> io::Result<()> {
    retained.debt.validate()?;
    let root_identity = identity_for_directory(root)?;
    if !root_identity.same_directory(&retained.debt.cache_root) {
        return Err(invalid_record(
            "cache root changed during rotation recovery",
        ));
    }
    let committed_name = RotationDebt::record_component(&retained.debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&retained.debt.repository)?;
    let committed = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("committed rotation debt disappeared"))?;
    if committed.identity != retained.marker || committed.bytes != encode(&retained.debt)? {
        return Err(invalid_record("committed rotation debt changed"));
    }
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "unpublished sidecar scratch conflicts with committed rotation debt",
        ));
    }
    ensure_component_identity(root.as_raw_fd(), &committed_name, retained.marker)
}

fn verify_named_rotation_tree(
    root: &File,
    retained: &RetainedRotationDebt,
    expected_step: RecoveryStep,
    store_name: &CStr,
    expected_identity: &DirectoryIdentity,
) -> io::Result<()> {
    verify_retained_sidecar(root, retained)?;
    if recovery_step_at(root, &retained.debt)? != expected_step {
        return Err(invalid_record(
            "rotation state changed during witness setup",
        ));
    }
    let named = directory_identity_at(root.as_raw_fd(), store_name)?
        .ok_or_else(|| invalid_record("rotation tree disappeared during witness setup"))?;
    if !named.same_directory(expected_identity) {
        return Err(invalid_record(
            "rotation tree name changed during witness setup",
        ));
    }
    Ok(())
}

/// Read the committed witness. A scratch file is not authority: publication
/// becomes real only when the fully-synced scratch is atomically renamed to
/// the committed name.
pub(crate) fn read(
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<RetainedRotationDebt>> {
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    let committed_name = RotationDebt::record_component(repository)?;
    let Some(file) = read_component(root.as_raw_fd(), &committed_name)? else {
        // A scratch file has no authority until atomic publication.
        return Ok(None);
    };
    let scratch_name = RotationDebt::scratch_component(repository)?;
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "committed rotation witness conflicts with an unpublished scratch",
        ));
    }
    decode_retained(file, repository, &root_identity).map(Some)
}

/// Read a committed debt, or promote a fully validated pre-publication
/// scratch record. A malformed scratch may only be discarded by `publish`
/// after it proves the original store is still at its exact source inode and
/// no retired or committed state exists.
fn read_or_promote_scratch_with_root_guard(
    cache_root: &Path,
    repository: &str,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Option<RetainedRotationDebt>> {
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(invalid_record(
                "preparation cache root is not a real directory",
            ));
        }
        Ok(_) => {}
    }
    if let Some(retained) = read(cache_root, repository)? {
        return Ok(Some(retained));
    }

    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    let scratch_name = RotationDebt::scratch_component(repository)?;
    let Some(scratch) = read_component(root.as_raw_fd(), &scratch_name)? else {
        return Ok(None);
    };
    match serde_json::from_slice::<RotationDebt>(&scratch.bytes) {
        Ok(debt) => {
            debt.validate()?;
            if let Some(error) = unproven_renumbered_record(
                &debt.cache_root,
                &root_identity,
                "scratch rotation witness",
            ) {
                return Err(error);
            }
            if debt.repository != repository
                || !debt.cache_root.same_directory(&root_identity)
                || scratch.bytes != encode(&debt)?
            {
                return Err(invalid_record(
                    "scratch rotation witness does not match its cache root and repository",
                ));
            }
            validate_root()?;
            publish_with_root_guard(cache_root, debt, validate_root).map(Some)
        }
        Err(_) => {
            let store_name = component(repository)?;
            let original_store = directory_identity_at(root.as_raw_fd(), &store_name)?
                .ok_or_else(|| invalid_record("malformed scratch has no original cache store"))?;
            let proposed = RotationDebt::new(
                repository,
                &new_transaction_id(),
                root_identity,
                original_store,
            )?;
            validate_root()?;
            publish_with_root_guard(cache_root, proposed, validate_root).map(Some)
        }
    }
}

fn has_fixed_retired_store(cache_root: &Path, repository: &str) -> io::Result<bool> {
    match std::fs::symlink_metadata(cache_root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(invalid_record(
                "preparation cache root is not a real directory",
            ));
        }
        Ok(_) => {}
    }
    let root = open_cache_root(cache_root)?;
    entry_exists(
        root.as_raw_fd(),
        &component(&format!("{repository}.retired"))?,
    )
}

fn directory_names(
    directory: &File,
    max_entries: usize,
    deadline: Instant,
) -> io::Result<(Vec<OsString>, bool)> {
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is live; openat returns an independent descriptor for
    // the same pinned directory without traversing any child component.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is readable and uniquely transferred to fdopendir on success.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and did not take ownership of fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }

    let mut names = Vec::new();
    loop {
        if Instant::now() >= deadline || names.len() >= max_entries {
            // SAFETY: stream is the unique live DIR* returned above.
            unsafe { libc::closedir(stream) };
            return Ok((names, false));
        }
        // SAFETY: errno is thread-local and writable before the readdir call.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream remains live and is closed only after copying the name.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno is thread-local and readable on this thread.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is uniquely owned and closed exactly once.
            unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            return Ok((names, true));
        }
        // SAFETY: d_name is NUL-terminated and valid until the next readdir;
        // copy it before advancing the stream.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            names.push(OsString::from_vec(name.to_vec()));
        }
    }
}

/// Publish a debt record by writing an exclusive scratch file, syncing it,
/// and atomically publishing it with a no-replace rename. A crash before that
/// rename leaves only non-authoritative scratch. A valid scratch is promoted
/// on retry; an incomplete one may be discarded only while the original store
/// remains at its source name and no retired or committed witness exists.
///
/// The caller must hold the same repository-scoped preparation-cache lease
/// across source validation, publication, and rotation.
#[cfg(test)]
pub(crate) fn publish(
    cache_root: &Path,
    proposed: RotationDebt,
) -> io::Result<RetainedRotationDebt> {
    publish_with_root_guard(cache_root, proposed, &mut || Ok(()))
}

pub(crate) fn publish_with_root_guard(
    cache_root: &Path,
    proposed: RotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetainedRotationDebt> {
    proposed.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&proposed.cache_root) {
        return Err(invalid_record("cache root changed before debt publication"));
    }
    let current_name = component(&proposed.repository)?;
    let current_store =
        directory_identity_at(root.as_raw_fd(), &current_name)?.ok_or_else(|| {
            invalid_record("original cache store disappeared before debt publication")
        })?;
    if !current_store.same_directory(&proposed.original_store) {
        return Err(invalid_record(
            "original cache store changed before debt publication",
        ));
    }

    let committed_name = RotationDebt::record_component(&proposed.repository)?;
    let scratch_name = RotationDebt::scratch_component(&proposed.repository)?;
    let retired_name = component(&proposed.retired_component)?;
    if entry_exists(root.as_raw_fd(), &retired_name)? {
        return Err(invalid_record("retired cache path already exists"));
    }

    let committed = read_component(root.as_raw_fd(), &committed_name)?;
    let scratch = read_component(root.as_raw_fd(), &scratch_name)?;
    if let Some(existing) = committed {
        let retained = decode_retained(existing, &proposed.repository, &root_identity)?;
        if retained.debt.original_store != proposed.original_store {
            return Err(invalid_record(
                "a different rotation debt is already recorded",
            ));
        }
        if scratch.is_some() {
            return Err(invalid_record(
                "committed rotation witness conflicts with an unpublished scratch",
            ));
        }
        return Ok(retained);
    }

    if let Some(scratch) = scratch {
        match serde_json::from_slice::<RotationDebt>(&scratch.bytes) {
            Ok(debt) => {
                debt.validate()?;
                if debt.repository != proposed.repository
                    || !debt.cache_root.same_directory(&root_identity)
                    || debt.original_store != proposed.original_store
                    || scratch.bytes != encode(&debt)?
                {
                    return Err(invalid_record(
                        "scratch rotation witness does not match the unchanged source store",
                    ));
                }
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                ensure_fresh_stage_with_root_guard(cache_root, &proposed, false, validate_root)?;
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                ensure_component_identity(root.as_raw_fd(), &scratch_name, scratch.identity)?;
                validate_root()?;
                rename_noreplace(
                    root.as_raw_fd(),
                    &scratch_name,
                    root.as_raw_fd(),
                    &committed_name,
                )?;
                root.sync_all()?;
                let file = read_component(root.as_raw_fd(), &committed_name)?
                    .ok_or_else(|| invalid_record("published rotation witness disappeared"))?;
                if file.identity != scratch.identity || file.bytes != scratch.bytes {
                    return Err(invalid_record("published rotation witness was replaced"));
                }
                return decode_retained(file, &proposed.repository, &root_identity);
            }
            Err(_) => {
                // A syntactically incomplete scratch was never published, so
                // rotation could not have started. Revalidate source and all
                // publication names before reclaiming this exact private file.
                ensure_original_source_unchanged(
                    root.as_raw_fd(),
                    &proposed,
                    &current_name,
                    &retired_name,
                    &committed_name,
                )?;
                validate_root()?;
                remove_scratch(root.as_raw_fd(), &scratch_name, &scratch)?;
                root.sync_all()?;
            }
        }
    }

    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    ensure_fresh_stage_with_root_guard(cache_root, &proposed, false, validate_root)?;
    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    let bytes = encode(&proposed)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation debt exceeds its size limit"));
    }
    validate_root()?;
    let mut scratch = create_regular_exclusive(root.as_raw_fd(), &scratch_name)?;
    validate_root()?;
    scratch.write_all(&bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || !is_private_owned_file(&metadata)
        || metadata.len() != bytes.len() as u64
    {
        return Err(invalid_record(
            "scratch rotation witness changed while writing",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);
    ensure_original_source_unchanged(
        root.as_raw_fd(),
        &proposed,
        &current_name,
        &retired_name,
        &committed_name,
    )?;
    ensure_component_identity(root.as_raw_fd(), &scratch_name, identity)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &scratch_name,
        root.as_raw_fd(),
        &committed_name,
    )?;
    root.sync_all()?;
    let file = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("published rotation witness disappeared"))?;
    if file.identity != identity || file.bytes != bytes {
        return Err(invalid_record("published rotation witness was replaced"));
    }
    decode_retained(file, &proposed.repository, &root_identity)
}

/// Restore the cache-root witness from a previously committed external
/// journal row. The external row is the durable publication authority when a
/// crash occurred before the in-cache witness was published or after it was
/// cleared. The caller holds the repository's exclusive preparation lease.
fn restore_from_journal_with_root_guard(
    cache_root: &Path,
    debt: &RotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<RetainedRotationDebt> {
    debt.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record("cache root changed before journal recovery"));
    }
    match recovery_step_at(&root, debt)? {
        RecoveryStep::ClearCompletedDebt => {}
        RecoveryStep::Conflict => {
            return Err(invalid_record(
                "journal rotation debt conflicts with current cache state",
            ));
        }
        RecoveryStep::RenameOriginalStore
        | RecoveryStep::RemoveRetiredStore
        | RecoveryStep::CreateFreshStore => {}
    }

    let committed_name = RotationDebt::record_component(&debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&debt.repository)?;
    let bytes = encode(debt)?;
    if let Some(existing) = read_component(root.as_raw_fd(), &committed_name)? {
        let retained = decode_retained(existing, &debt.repository, &root_identity)?;
        if retained.debt != *debt || read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
            return Err(invalid_record(
                "journal rotation witness conflicts with in-cache state",
            ));
        }
        return Ok(retained);
    }

    if let Some(scratch) = read_component(root.as_raw_fd(), &scratch_name)? {
        if scratch.bytes == bytes
            && decode_retained(
                ReadComponent {
                    bytes: scratch.bytes.clone(),
                    identity: scratch.identity,
                },
                &debt.repository,
                &root_identity,
            )
            .is_ok()
        {
            ensure_component_identity(root.as_raw_fd(), &scratch_name, scratch.identity)?;
            if recovery_step_at(&root, debt)? == RecoveryStep::Conflict {
                return Err(invalid_record(
                    "journal recovery state changed before scratch promotion",
                ));
            }
            validate_root()?;
            rename_noreplace(
                root.as_raw_fd(),
                &scratch_name,
                root.as_raw_fd(),
                &committed_name,
            )?;
            root.sync_all()?;
            let file = read_component(root.as_raw_fd(), &committed_name)?
                .ok_or_else(|| invalid_record("restored rotation witness disappeared"))?;
            if file.identity != scratch.identity || file.bytes != bytes {
                return Err(invalid_record("restored rotation witness was replaced"));
            }
            return decode_retained(file, &debt.repository, &root_identity);
        }
        // The external row is the exact published intent. A private
        // incomplete scratch file has no authority and can be discarded only
        // after the root and expected recovery state still match.
        if recovery_step_at(&root, debt)? == RecoveryStep::Conflict {
            return Err(invalid_record(
                "journal recovery state changed before scratch cleanup",
            ));
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &scratch_name, &scratch)?;
        root.sync_all()?;
    }

    let step = recovery_step_at(&root, debt)?;
    if matches!(
        step,
        RecoveryStep::Conflict | RecoveryStep::ClearCompletedDebt
    ) {
        return Err(invalid_record(
            "journal recovery state changed before witness creation",
        ));
    }
    validate_root()?;
    let mut scratch = create_regular_exclusive(root.as_raw_fd(), &scratch_name)?;
    validate_root()?;
    scratch.write_all(&bytes)?;
    scratch.sync_all()?;
    let metadata = scratch.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || !is_private_owned_file(&metadata)
        || metadata.len() != bytes.len() as u64
    {
        return Err(invalid_record(
            "restored rotation scratch changed while writing",
        ));
    }
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(scratch);
    if recovery_step_at(&root, debt)? != step {
        return Err(invalid_record(
            "journal recovery state changed before witness publication",
        ));
    }
    ensure_component_identity(root.as_raw_fd(), &scratch_name, identity)?;
    validate_root()?;
    rename_noreplace(
        root.as_raw_fd(),
        &scratch_name,
        root.as_raw_fd(),
        &committed_name,
    )?;
    root.sync_all()?;
    let file = read_component(root.as_raw_fd(), &committed_name)?
        .ok_or_else(|| invalid_record("restored rotation witness disappeared"))?;
    if file.identity != identity || file.bytes != bytes {
        return Err(invalid_record("restored rotation witness was replaced"));
    }
    decode_retained(file, &debt.repository, &root_identity)
}

/// Remove only the exact witness after a descriptor-relative recovery check
/// proves the old tree absent and the fresh store empty. The caller must hold
/// the same per-repository preparation-cache lease used by every preparation
/// writer and rotation recovery operation.
///
/// Classification alone is not mutation authority: this function pins and
/// verifies the cache-root descriptor, repeats the completed-state check,
/// re-reads the exact canonical witness, and checks its inode immediately
/// before descriptor-relative unlink. There is deliberately no rename-to-
/// tombstone step: after the old tree is gone, a crash after unlink but before
/// directory sync can at worst leave an unnecessary witness, never hide old
/// cache data or strand unbounded removal tombstones.
#[cfg(test)]
pub(crate) fn clear_completed(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
) -> io::Result<()> {
    clear_completed_with_root_guard(cache_root, retained, &mut || Ok(()))
}

fn clear_completed_with_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    clear_completed_with_sync_and_root_guard(cache_root, retained, File::sync_all, validate_root)
}

#[cfg(test)]
fn clear_completed_with_sync(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    sync_root: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    clear_completed_with_sync_and_root_guard(cache_root, retained, sync_root, &mut || Ok(()))
}

fn clear_completed_with_sync_and_root_guard(
    cache_root: &Path,
    retained: &RetainedRotationDebt,
    sync_root: impl FnOnce(&File) -> io::Result<()>,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    validate_root()?;
    retained.debt.validate()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&retained.debt.cache_root) {
        return Err(invalid_record("cache root changed before debt removal"));
    }
    let name = RotationDebt::record_component(&retained.debt.repository)?;
    let scratch_name = RotationDebt::scratch_component(&retained.debt.repository)?;
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some() {
        return Err(invalid_record(
            "unpublished scratch prevents clearing completed rotation debt",
        ));
    }
    if recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt {
        return Err(invalid_record("rotation debt is not in a clearable state"));
    }
    let current = read_component(root.as_raw_fd(), &name)?
        .ok_or_else(|| invalid_record("rotation witness disappeared before removal"))?;
    if current.identity != retained.marker || current.bytes != encode(&retained.debt)? {
        return Err(invalid_record("rotation witness changed before removal"));
    }
    if read_component(root.as_raw_fd(), &scratch_name)?.is_some()
        || recovery_step_at(&root, &retained.debt)? != RecoveryStep::ClearCompletedDebt
    {
        return Err(invalid_record(
            "rotation state changed before completed witness removal",
        ));
    }
    let final_witness = read_component(root.as_raw_fd(), &name)?
        .ok_or_else(|| invalid_record("rotation witness disappeared before removal"))?;
    if final_witness.identity != retained.marker || final_witness.bytes != encode(&retained.debt)? {
        return Err(invalid_record("rotation witness changed before removal"));
    }
    ensure_component_identity(root.as_raw_fd(), &name, retained.marker)?;
    validate_root()?;
    unlink_component(root.as_raw_fd(), &name)?;
    sync_root(&root)
}

pub(crate) fn encode(debt: &RotationDebt) -> io::Result<Vec<u8>> {
    serde_json::to_vec(debt)
        .map_err(|error| invalid_record(&format!("could not encode debt: {error}")))
}

fn decode_retained(
    file: ReadComponent,
    repository: &str,
    root_identity: &DirectoryIdentity,
) -> io::Result<RetainedRotationDebt> {
    let debt: RotationDebt = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("rotation witness is malformed: {error}")))?;
    debt.validate()?;
    if let Some(error) =
        unproven_renumbered_record(&debt.cache_root, root_identity, "rotation witness")
    {
        return Err(error);
    }
    if debt.repository != repository
        || !debt.cache_root.same_directory(root_identity)
        || file.bytes != encode(&debt)?
    {
        return Err(invalid_record(
            "rotation witness does not match its location",
        ));
    }
    Ok(RetainedRotationDebt {
        debt,
        marker: file.identity,
    })
}

struct ReadComponent {
    bytes: Vec<u8>,
    identity: FileIdentity,
}

fn read_component(parent_fd: RawFd, name: &CStr) -> io::Result<Option<ReadComponent>> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. openat returns a new descriptor on success.
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error);
    }
    // SAFETY: fd is the fresh descriptor returned by the successful openat
    // above; ownership is transferred to File exactly once.
    let file = unsafe { File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if !is_private_owned_file(&before) {
        return Err(invalid_record(
            "rotation witness must be a private, owner-controlled regular file",
        ));
    }
    if before.len() > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation witness exceeds its size limit"));
    }
    let identity = FileIdentity {
        device: before.dev(),
        inode: before.ino(),
    };
    let mut reader = file.take(MAX_RECORD_BYTES + 1);
    let mut bytes = Vec::with_capacity(before.len() as usize);
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation witness exceeds its size limit"));
    }
    let after = reader.get_ref().metadata()?;
    if !is_private_owned_file(&after)
        || after.dev() != identity.device
        || after.ino() != identity.inode
        || after.len() != bytes.len() as u64
        || before.len() != bytes.len() as u64
    {
        return Err(invalid_record("rotation witness changed while being read"));
    }
    Ok(Some(ReadComponent { bytes, identity }))
}

fn create_regular_exclusive(parent_fd: RawFd, name: &CStr) -> io::Result<File> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. O_EXCL creates a new descriptor without following links.
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_WRONLY
                | libc::O_CREAT
                | libc::O_EXCL
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
            0o600 as libc::mode_t as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by the successful openat
    // above; ownership is transferred to File exactly once.
    let file = unsafe { File::from_raw_fd(fd) };
    normalize_created_file_mode(&file, 0o600 as libc::mode_t)?;
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) {
        return Err(invalid_record(
            "new rotation witness is not a private regular file",
        ));
    }
    Ok(file)
}

fn normalize_created_file_mode(file: &File, mode: libc::mode_t) -> io::Result<()> {
    // SAFETY: file is a live descriptor for an entry created by this call.
    if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) || u64::from(metadata.mode() & 0o777) != u64::from(mode) {
        return Err(invalid_record(
            "new private storage file did not retain its required owner mode",
        ));
    }
    Ok(())
}

fn normalize_created_directory_mode(
    parent_fd: RawFd,
    name: &CStr,
    mode: libc::mode_t,
) -> io::Result<()> {
    let before = stat_component(parent_fd, name)?;
    if before.st_mode & libc::S_IFMT != libc::S_IFDIR || before.st_uid != current_effective_uid() {
        return Err(invalid_record(
            "new preparation-cache namespace is not an owner-controlled directory",
        ));
    }
    // SAFETY: parent_fd is pinned and name is a single component. The
    // no-follow flag prevents changing a replacement symlink target.
    if unsafe { libc::fchmodat(parent_fd, name.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let after = stat_component(parent_fd, name)?;
    if after.st_mode & libc::S_IFMT != libc::S_IFDIR
        || after.st_uid != current_effective_uid()
        || after.st_dev != before.st_dev
        || after.st_ino != before.st_ino
        || after.st_mode & 0o777 != mode
    {
        return Err(invalid_record(
            "new preparation-cache namespace identity or owner mode changed",
        ));
    }
    Ok(())
}

fn stat_component(parent_fd: RawFd, name: &CStr) -> io::Result<libc::stat> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is live and name is a single NUL-terminated
    // component; stat points to writable storage.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat returned success and initialized the result.
    Ok(unsafe { stat.assume_init() })
}

fn open_cache_root(path: &Path) -> io::Result<File> {
    let directory = open_directory(path)?;
    if !is_owned_cache_directory(&directory.metadata()?) {
        return Err(invalid_record(
            "preparation cache root must be user-owned and not group/world-writable",
        ));
    }
    Ok(directory)
}

fn open_directory(path: &Path) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid_record("cache root path contains NUL"))?;
    // SAFETY: path is a live NUL-terminated CString and open returns a new fd.
    let fd = unsafe { libc::open(path.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by successful open above.
    let directory = unsafe { File::from_raw_fd(fd) };
    if !directory.metadata()?.is_dir() {
        return Err(invalid_record("cache root is not a directory"));
    }
    Ok(directory)
}

fn open_directory_at(parent_fd: RawFd, name: &CStr) -> io::Result<File> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. openat returns a new fd on success.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by successful openat above.
    let directory = unsafe { File::from_raw_fd(fd) };
    if !directory.metadata()?.is_dir() {
        return Err(invalid_record("cache entry is not a directory"));
    }
    Ok(directory)
}

fn directory_is_empty_at(parent_fd: RawFd, name: &CStr) -> io::Result<bool> {
    let directory = open_directory_at(parent_fd, name)?;
    directory_is_empty(&directory)
}

fn directory_is_empty(directory: &File) -> io::Result<bool> {
    directory_contains_only(directory, None)
}

/// Return true when the pinned directory has no entries except an optional
/// single known component. The directory stream is opened relative to the
/// retained descriptor so path replacement cannot redirect this check.
fn directory_contains_only(directory: &File, allowed: Option<&CStr>) -> io::Result<bool> {
    let allowed = allowed.map(CStr::to_bytes).into_iter().collect::<Vec<_>>();
    directory_contains_only_names(directory, &allowed)
}

fn preparation_root_contains_only_names(
    directory: &File,
    allowed: &[&[u8]],
    deadline: Instant,
) -> io::Result<bool> {
    if allowed.len() > PREPARATION_ROOT_MAX_ENTRIES {
        return Err(invalid_record(
            "preparation-cache root entry allowlist exceeds its bound",
        ));
    }
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is a live directory fd and dot is one component.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fdopendir takes ownership of the successfully opened fd.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and did not consume fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }
    let mut found = Vec::<Vec<u8>>::with_capacity(allowed.len());
    loop {
        if Instant::now() >= deadline {
            // SAFETY: stream is still live and is closed exactly once.
            unsafe { libc::closedir(stream) };
            return Err(deadline_error());
        }
        // SAFETY: errno is the current thread's writable error slot.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream is live and readdir returns storage owned by stream.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno is the current thread's readable error slot.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is live and is closed exactly once.
            let close_result = unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            if close_result != 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(true);
        }
        // SAFETY: d_name is NUL-terminated storage owned by the live stream.
        let entry_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if entry_name == b"." || entry_name == b".." {
            continue;
        }
        let finder_metadata_is_regular = entry_name != b".DS_Store"
            || matches!(
                stat_component(
                    directory.as_raw_fd(),
                    &component(".DS_Store").expect("constant is a valid component"),
                ),
                Ok(stat) if stat.st_mode & libc::S_IFMT == libc::S_IFREG
            );
        if found.len() >= allowed.len()
            || !allowed.contains(&entry_name)
            || !finder_metadata_is_regular
            || found.iter().any(|known| known.as_slice() == entry_name)
        {
            // SAFETY: stream is live and is closed exactly once.
            let close_result = unsafe { libc::closedir(stream) };
            if close_result != 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(false);
        }
        found.push(entry_name.to_vec());
    }
}

fn directory_contains_only_names(directory: &File, allowed: &[&[u8]]) -> io::Result<bool> {
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is a live directory descriptor and dot is a single
    // NUL-terminated component. openat returns an independent descriptor.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a readable directory descriptor transferred from File;
    // fdopendir owns it on success.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and therefore did not consume fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }
    loop {
        // SAFETY: the returned errno pointer is thread-local and writable.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream is the live DIR* returned by fdopendir and is closed
        // only after this entry has been consumed.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno pointer is thread-local and readable on this thread.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is the live DIR* returned by fdopendir and is
            // closed exactly once here.
            unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            return Ok(true);
        }
        // SAFETY: entry points into stream-owned readdir storage and d_name is
        // NUL-terminated; the bytes are copied/inspected before the next call.
        let entry_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if entry_name != b"." && entry_name != b".." && !allowed.contains(&entry_name) {
            // SAFETY: stream is the live DIR* returned by fdopendir and is
            // closed exactly once here.
            unsafe { libc::closedir(stream) };
            return Ok(false);
        }
    }
}

#[cfg(target_os = "linux")]
fn directory_errno_location() -> *mut libc::c_int {
    // SAFETY: libc returns the current thread's errno slot.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
fn directory_errno_location() -> *mut libc::c_int {
    // SAFETY: libc returns the current thread's errno slot.
    unsafe { libc::__error() }
}

static NEXT_TRANSACTION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn new_transaction_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    format!(
        "{nanos:016x}{:08x}{:08x}",
        std::process::id(),
        NEXT_TRANSACTION.fetch_add(1, Ordering::Relaxed) as u32
    )
}

fn identity_for_directory(directory: &File) -> io::Result<DirectoryIdentity> {
    let metadata = directory.metadata()?;
    if !is_owned_cache_directory(&metadata) {
        return Err(invalid_record(
            "cache directory must be user-owned and not group/world-writable",
        ));
    }
    Ok(DirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        filesystem_id: filesystem_id(directory.as_raw_fd())?,
    })
}

fn directory_identity_at(parent_fd: RawFd, name: &CStr) -> io::Result<Option<DirectoryIdentity>> {
    match open_directory_at(parent_fd, name) {
        Ok(directory) => identity_for_directory(&directory).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn filesystem_id(fd: RawFd) -> io::Result<String> {
    let mut stat = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: fd is a live directory descriptor and stat points to writable
    // storage for the complete statfs result.
    if unsafe { libc::fstatfs(fd, stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatfs returned success and initialized the complete structure.
    let stat = unsafe { stat.assume_init() };
    let fsid = std::ptr::addr_of!(stat.f_fsid).cast::<u8>();
    // SAFETY: fsid points to the live f_fsid field and the length is exactly
    // that field's initialized size; the slice is read-only.
    let bytes = unsafe { std::slice::from_raw_parts(fsid, mem::size_of_val(&stat.f_fsid)) };
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(encoded)
}

fn entry_exists(parent_fd: RawFd, name: &CStr) -> io::Result<bool> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is a live directory descriptor; name is a valid
    // component and stat points to writable storage for fstatat's result.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::NotFound {
        Ok(false)
    } else {
        Err(error)
    }
}

fn ensure_original_source_unchanged(
    root_fd: RawFd,
    debt: &RotationDebt,
    current_name: &CStr,
    retired_name: &CStr,
    committed_name: &CStr,
) -> io::Result<()> {
    let current = directory_identity_at(root_fd, current_name)?;
    if !current.is_some_and(|identity| identity.same_directory(&debt.original_store))
        || entry_exists(root_fd, retired_name)?
        || entry_exists(root_fd, committed_name)?
    {
        return Err(invalid_record(
            "original cache store changed before rotation debt publication",
        ));
    }
    Ok(())
}

fn current_effective_uid() -> u32 {
    // SAFETY: geteuid has no pointer or memory preconditions.
    unsafe { libc::geteuid() }
}

fn is_private_owned_file(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file()
        && metadata.nlink() == 1
        && metadata.uid() == current_effective_uid()
        && metadata.mode() & 0o077 == 0
}

fn is_owned_cache_directory(metadata: &std::fs::Metadata) -> bool {
    metadata.is_dir() && metadata.uid() == current_effective_uid() && metadata.mode() & 0o022 == 0
}

fn remove_scratch(parent_fd: RawFd, name: &CStr, expected: &ReadComponent) -> io::Result<()> {
    let current = read_component(parent_fd, name)?
        .ok_or_else(|| invalid_record("rotation scratch disappeared before removal"))?;
    if current.identity != expected.identity || current.bytes != expected.bytes {
        return Err(invalid_record("rotation scratch changed before removal"));
    }
    ensure_component_identity(parent_fd, name, expected.identity)?;
    unlink_component(parent_fd, name)
}

fn ensure_component_identity(
    parent_fd: RawFd,
    name: &CStr,
    expected: FileIdentity,
) -> io::Result<()> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is a live directory descriptor; name is a valid
    // component and stat points to writable storage for fstatat's result.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat returned success and initialized the complete structure.
    let stat = unsafe { stat.assume_init() };
    #[cfg(target_os = "linux")]
    let device = stat.st_dev;
    #[cfg(target_os = "macos")]
    let device = u64::try_from(stat.st_dev)
        .map_err(|_| invalid_record("negative device number in rotation witness"))?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG
        || stat.st_nlink != 1
        || stat.st_uid != current_effective_uid()
        || stat.st_mode & 0o077 != 0
        || device != expected.device
        || stat.st_ino != expected.inode
    {
        return Err(invalid_record("rotation witness identity changed"));
    }
    Ok(())
}

fn rename_noreplace(
    parent_fd: RawFd,
    from: &CStr,
    to_parent_fd: RawFd,
    to: &CStr,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    // SAFETY: both directory descriptors are live; from/to are NUL-terminated
    // single components and RENAME_EXCL prevents replacement of the target.
    let result = unsafe {
        libc::renameatx_np(
            parent_fd,
            from.as_ptr(),
            to_parent_fd,
            to.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    // SAFETY: `SYS_renameat2` receives the Linux renameat2 ABI arguments;
    // both directory descriptors are live, `from` and `to` are valid
    // NUL-terminated single components, and RENAME_NOREPLACE forbids replacing
    // an existing target. A syscall failure is returned below without fallback.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            parent_fd,
            from.as_ptr(),
            to_parent_fd,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn unlink_component(parent_fd: RawFd, name: &CStr) -> io::Result<()> {
    // SAFETY: parent_fd is a live directory descriptor and name is a
    // NUL-terminated single component. Callers revalidate the exact inode and
    // hold the repository-scoped cooperative lease before unlinking.
    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn component(name: &str) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(invalid_record("rotation path is not one component"));
    }
    CString::new(name).map_err(|_| invalid_record("rotation path contains NUL"))
}

fn is_hex(value: &str, min_len: usize, max_len: usize) -> bool {
    (min_len..=max_len).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").expect("writing to String cannot fail");
    }
    encoded
}

fn invalid_record(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        DebtProbe, DirectoryIdentity, RECORD_PREFIX, RecoveryStep, RotationDebt, SCRATCH_SUFFIX,
        classify_recovery, inventory, new_transaction_id, probe, publish, read, recover,
        recovery_step,
    };
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    const REPOSITORY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const TRANSACTION: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn directory_identity_rejects_a_different_filesystem() {
        let worktree = DirectoryIdentity {
            device: 7,
            inode: 11,
            filesystem_id: "aabb".into(),
        };
        let same_filesystem = DirectoryIdentity {
            device: 7,
            inode: 12,
            filesystem_id: "aabb".into(),
        };
        let different_device = DirectoryIdentity {
            device: 8,
            inode: 12,
            filesystem_id: "aabb".into(),
        };
        let different_filesystem_id = DirectoryIdentity {
            device: 7,
            inode: 12,
            filesystem_id: "ccdd".into(),
        };

        assert!(worktree.same_filesystem(&same_filesystem));
        assert!(!worktree.same_filesystem(&different_device));
        assert!(!worktree.same_filesystem(&different_filesystem_id));
    }

    fn initialize_test_cache_root(
        path: &Path,
        expected_root_identity: &[u8],
        pinned_directory: &std::fs::File,
        journal_has_rows_under_root: impl Fn() -> std::io::Result<bool>,
    ) -> std::io::Result<super::InitializedPreparationCacheRoot> {
        let coordinator_db_path = path
            .parent()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing test parent")
            })?
            .join("host-resources.db");
        super::initialize_preparation_cache_root(
            path,
            expected_root_identity,
            pinned_directory,
            &coordinator_db_path,
            journal_has_rows_under_root,
        )
    }

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, RotationDebt) {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("preparation-cache");
        fs::create_dir(&cache_root).unwrap();
        let store = cache_root.join(REPOSITORY);
        fs::create_dir(&store).unwrap();
        fs::write(store.join("package-index"), b"cached").unwrap();
        let root = DirectoryIdentity::capture(&cache_root).unwrap();
        let original = DirectoryIdentity::capture(&store).unwrap();
        let debt = RotationDebt::new(REPOSITORY, TRANSACTION, root, original).unwrap();
        (temp, cache_root, debt)
    }

    fn completed_journal_rotation_fixture() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        std::path::PathBuf,
        RotationDebt,
        Vec<u8>,
        Vec<u8>,
    ) {
        use crate::gc::{PinnedTreeRemoval, TreeRemoval};

        let (temp, cache_root, debt) = fixture();
        let resource_db = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("host-resources.db");
        let retained = publish(&cache_root, debt.clone()).unwrap();
        let payload = super::encode(&debt).unwrap();
        let root_identity = debt.cache_root.encode().unwrap();
        crate::preparation::rotation_journal::publish(
            &resource_db,
            &cache_root,
            &root_identity,
            REPOSITORY,
            &payload,
        )
        .unwrap();

        let proof = super::ensure_fresh_stage(&cache_root, &debt, false).unwrap();
        let fresh_store_identity = proof.fresh_store.encode().unwrap();
        crate::preparation::rotation_journal::record_fresh_store_identity(
            &resource_db,
            &cache_root,
            &root_identity,
            REPOSITORY,
            &payload,
            &fresh_store_identity,
        )
        .unwrap();

        super::retire_original_store(&cache_root, &retained).unwrap();
        let witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        let retired_path = cache_root.join(debt.retired_component());
        let pinned = PinnedTreeRemoval::open(&retired_path).unwrap();
        assert_eq!(
            pinned
                .remove_verified_witness(witness.component().unwrap(), None, |bytes| {
                    witness.validate_bytes(bytes)
                })
                .unwrap(),
            TreeRemoval::Complete
        );
        super::create_fresh_store(&cache_root, &retained).unwrap();
        super::clear_completed(&cache_root, &retained).unwrap();

        assert!(super::read(&cache_root, REPOSITORY).unwrap().is_none());
        assert!(cache_root.join(REPOSITORY).is_dir());
        assert_eq!(
            fs::read_dir(cache_root.join(REPOSITORY)).unwrap().count(),
            0
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY
            )
            .unwrap()
            .is_some()
        );

        (
            temp,
            cache_root,
            resource_db,
            debt,
            payload,
            fresh_store_identity,
        )
    }

    fn publish_stage_intent(cache_root: &std::path::Path, debt: &RotationDebt) {
        let root = super::open_cache_root(cache_root).unwrap();
        let intent = super::select_fresh_stage_intent(&root, debt, false).unwrap();
        let intent_name = RotationDebt::fresh_stage_intent_component(&debt.repository).unwrap();
        let scratch_name =
            RotationDebt::fresh_stage_intent_scratch_component(&debt.repository).unwrap();
        let bytes = super::encode_fresh_stage_intent(&intent).unwrap();
        super::publish_control_file(&root, &intent_name, &scratch_name, &bytes).unwrap();
    }

    fn assert_rotation_inventory_blocked(cache_root: &std::path::Path) {
        let inventory = inventory(
            cache_root,
            100,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(inventory.complete);
        assert!(inventory.repositories.iter().any(|repo| repo == REPOSITORY));
        assert!(inventory.blocked_repositories.contains(REPOSITORY));
    }

    #[test]
    fn inventory_and_recovery_finish_a_committed_rotation() {
        let (_temp, cache_root, debt) = fixture();
        publish(&cache_root, debt.clone()).unwrap();
        let inventory = inventory(
            &cache_root,
            100,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(inventory.complete);
        assert_eq!(inventory.repositories, vec![REPOSITORY.to_owned()]);
        assert!(inventory.blocked_repositories.contains(REPOSITORY));

        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(progress.found_debt);
        assert!(progress.complete);
        assert!(progress.entries_reclaimed >= 2);
        assert!(cache_root.join(REPOSITORY).is_dir());
        assert_eq!(
            fs::read_dir(cache_root.join(REPOSITORY)).unwrap().count(),
            0
        );
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());
    }

    #[test]
    fn journal_recovery_finishes_when_sidecar_was_cleared_before_row_completion() {
        let (_temp, cache_root, resource_db, debt, payload, fresh_identity) =
            completed_journal_rotation_fixture();
        let root_identity = debt.cache_root.encode().unwrap();

        let row = crate::preparation::rotation_journal::load_record(
            &resource_db,
            &cache_root,
            &root_identity,
            REPOSITORY,
        )
        .unwrap()
        .expect("the first crash cut keeps the journal row");
        assert_eq!(row.payload, payload);
        assert_eq!(
            row.fresh_store_identity.as_deref(),
            Some(fresh_identity.as_slice())
        );

        let progress = super::recover_with_journal(
            &cache_root,
            &resource_db,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();

        assert!(progress.found_debt);
        assert!(progress.complete);
        assert!(
            crate::preparation::rotation_journal::load_record(
                &resource_db,
                &cache_root,
                &root_identity,
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn journal_recovery_rediscovers_proof_after_row_completion_before_proof_removal() {
        let (_temp, cache_root, resource_db, debt, payload, fresh_identity) =
            completed_journal_rotation_fixture();
        let root_identity = debt.cache_root.encode().unwrap();

        // Model a crash after the external row was removed but before the
        // root-level fresh-store proof could be removed.
        crate::preparation::rotation_journal::complete_verified(
            &resource_db,
            &cache_root,
            &root_identity,
            REPOSITORY,
            &payload,
            &fresh_identity,
        )
        .unwrap();
        assert!(
            crate::preparation::rotation_journal::load_record(
                &resource_db,
                &cache_root,
                &root_identity,
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY
            )
            .unwrap()
            .is_some()
        );

        let progress = super::recover_with_journal(
            &cache_root,
            &resource_db,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();

        assert!(progress.found_debt);
        assert!(progress.complete);
        assert!(
            crate::preparation::rotation_journal::load_record(
                &resource_db,
                &cache_root,
                &root_identity,
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn fresh_stage_proof_is_published_while_the_original_store_is_still_intact() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();

        let proof = super::ensure_fresh_stage(&cache_root, &debt, false).unwrap();

        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        let stage_path = cache_root.join(stage_name.to_str().unwrap());
        let stage_identity = DirectoryIdentity::capture(&stage_path).unwrap();
        assert!(stage_identity.same_directory(&proof.fresh_store));
        assert!(!proof.fresh_store.same_directory(&debt.original_store));
        assert_eq!(
            DirectoryIdentity::capture(&original_path).unwrap(),
            debt.original_store
        );
        assert_eq!(
            fs::read(original_path.join("package-index")).unwrap(),
            original_payload
        );
        super::validate_fresh_stage_state(&super::open_cache_root(&cache_root).unwrap(), &proof)
            .unwrap();
        assert_rotation_inventory_blocked(&cache_root);
    }

    #[test]
    fn replacement_stage_is_refused_without_deleting_either_directory() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();
        let proof = super::ensure_fresh_stage(&cache_root, &debt, false).unwrap();
        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        let stage_path = cache_root.join(stage_name.to_str().unwrap());
        let held_stage = fs::File::open(&stage_path).unwrap();
        let old_stage_identity = DirectoryIdentity::capture(&stage_path).unwrap();
        let moved_stage = cache_root.join("held-original-stage");

        fs::rename(&stage_path, &moved_stage).unwrap();
        fs::create_dir(&stage_path).unwrap();
        let replacement_identity = DirectoryIdentity::capture(&stage_path).unwrap();
        assert_ne!(replacement_identity, old_stage_identity);

        assert!(super::ensure_fresh_stage(&cache_root, &debt, false).is_err());
        assert!(
            super::validate_fresh_stage_state(
                &super::open_cache_root(&cache_root).unwrap(),
                &proof,
            )
            .is_err()
        );
        assert_eq!(
            DirectoryIdentity::capture(&stage_path).unwrap(),
            replacement_identity
        );
        assert_eq!(
            DirectoryIdentity::capture(&moved_stage).unwrap(),
            old_stage_identity
        );
        assert_eq!(
            fs::read(original_path.join("package-index")).unwrap(),
            original_payload
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_some()
        );
        assert_rotation_inventory_blocked(&cache_root);
        drop(held_stage);
    }

    #[test]
    fn foreign_transaction_intent_is_refused_without_touching_original_store() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();
        let foreign_debt = RotationDebt::new(
            REPOSITORY,
            "1123456789abcdef0123456789abcdef",
            debt.cache_root.clone(),
            debt.original_store.clone(),
        )
        .unwrap();
        publish_stage_intent(&cache_root, &foreign_debt);

        assert!(super::ensure_fresh_stage(&cache_root, &debt, false).is_err());
        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        assert!(!cache_root.join(stage_name.to_str().unwrap()).exists());
        assert_eq!(
            fs::read(original_path.join("package-index")).unwrap(),
            original_payload
        );
        let intent = super::read_fresh_stage_intent(
            &super::open_cache_root(&cache_root).unwrap(),
            REPOSITORY,
        )
        .unwrap()
        .unwrap();
        assert_eq!(intent.debt, foreign_debt);
        assert_rotation_inventory_blocked(&cache_root);
    }

    #[test]
    fn foreign_transaction_proof_is_refused_without_touching_original_store() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();
        let foreign_debt = RotationDebt::new(
            REPOSITORY,
            "2123456789abcdef0123456789abcdef",
            debt.cache_root.clone(),
            debt.original_store.clone(),
        )
        .unwrap();
        let proof = super::ensure_fresh_stage(&cache_root, &foreign_debt, false).unwrap();
        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        let stage_path = cache_root.join(stage_name.to_str().unwrap());
        let stage_identity = DirectoryIdentity::capture(&stage_path).unwrap();

        assert!(super::ensure_fresh_stage(&cache_root, &debt, false).is_err());
        assert_eq!(
            DirectoryIdentity::capture(&stage_path).unwrap(),
            stage_identity
        );
        assert_eq!(
            fs::read(original_path.join("package-index")).unwrap(),
            original_payload
        );
        let retained_proof = super::read_fresh_stage_proof(
            &super::open_cache_root(&cache_root).unwrap(),
            REPOSITORY,
        )
        .unwrap()
        .unwrap();
        assert_eq!(retained_proof, proof);
        assert_rotation_inventory_blocked(&cache_root);
    }

    #[test]
    fn intent_only_crash_is_inventory_visible_and_recoverable() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();
        publish_stage_intent(&cache_root, &debt);

        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        let stage_path = cache_root.join(stage_name.to_str().unwrap());
        assert!(!stage_path.exists());
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert_rotation_inventory_blocked(&cache_root);

        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();

        assert!(progress.complete);
        assert!(progress.found_debt);
        assert_eq!(fs::read_dir(&original_path).unwrap().count(), 0);
        assert_ne!(
            DirectoryIdentity::capture(&original_path).unwrap(),
            debt.original_store
        );
        assert_ne!(
            fs::read(original_path.join("package-index")).ok(),
            Some(original_payload)
        );
        assert!(!stage_path.exists());
        assert!(super::read(&cache_root, REPOSITORY).unwrap().is_none());
        assert!(
            super::read_fresh_stage_intent(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn staged_directory_before_proof_is_inventory_visible_and_recoverable() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        let original_payload = fs::read(original_path.join("package-index")).unwrap();
        publish_stage_intent(&cache_root, &debt);
        let stage_name = RotationDebt::fresh_stage_component(REPOSITORY).unwrap();
        let stage_path = cache_root.join(stage_name.to_str().unwrap());
        fs::create_dir(&stage_path).unwrap();
        let stage_identity = DirectoryIdentity::capture(&stage_path).unwrap();

        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert_rotation_inventory_blocked(&cache_root);

        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();

        assert!(progress.complete);
        assert!(progress.found_debt);
        assert_eq!(fs::read_dir(&original_path).unwrap().count(), 0);
        assert_eq!(
            DirectoryIdentity::capture(&original_path).unwrap(),
            stage_identity
        );
        assert_ne!(
            fs::read(original_path.join("package-index")).ok(),
            Some(original_payload)
        );
        assert!(!stage_path.exists());
        assert!(super::read(&cache_root, REPOSITORY).unwrap().is_none());
    }

    #[test]
    fn legacy_same_identity_empty_cache_without_tree_witness_is_refused() {
        let (_temp, cache_root, debt) = fixture();
        let original_path = cache_root.join(REPOSITORY);
        fs::remove_file(original_path.join("package-index")).unwrap();
        assert_eq!(
            DirectoryIdentity::capture(&original_path).unwrap(),
            debt.original_store
        );

        assert!(super::ensure_fresh_stage(&cache_root, &debt, true).is_err());
        assert!(
            super::read_fresh_stage_intent(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(fs::read_dir(original_path).unwrap().next().is_none());
    }

    #[test]
    fn inventory_keeps_fixed_retired_store_without_a_witness_blocked() {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("preparation-cache");
        fs::create_dir(&cache_root).unwrap();
        let retired = cache_root.join(format!("{REPOSITORY}.retired"));
        fs::create_dir(&retired).unwrap();
        fs::write(retired.join("payload"), b"preserve").unwrap();

        let inventory = inventory(
            &cache_root,
            100,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(inventory.complete);
        assert_eq!(inventory.repositories, vec![REPOSITORY.to_owned()]);
        assert!(inventory.blocked_repositories.contains(REPOSITORY));
        let error = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .expect_err("unwitnessed retired bytes are not deletion authority");
        assert!(!error.progress.complete);
        assert_eq!(fs::read(retired.join("payload")).unwrap(), b"preserve");
    }

    #[test]
    fn inventory_requires_a_real_observed_parent_for_absent_cache_root() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let absent = inventory(
            &parent.join("missing-cache"),
            100,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(absent.complete);
        assert!(absent.repositories.is_empty());

        let missing_parent = inventory(
            &parent.join("missing-parent/cache"),
            100,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .expect_err("a missing ancestor cannot prove the cache root is clear");
        assert_eq!(missing_parent.kind(), std::io::ErrorKind::NotFound);

        let alias = parent.join("parent-alias");
        symlink(&parent, &alias).unwrap();
        assert!(
            inventory(
                &alias.join("ambiguous-cache"),
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            )
            .is_err()
        );
    }

    #[test]
    fn bounded_probe_distinguishes_clear_pending_and_unknown_roots() {
        let temp = tempfile::tempdir().unwrap();
        let cache_root = temp.path().join("preparation-cache");
        fs::create_dir(&cache_root).unwrap();
        assert_eq!(
            probe(
                &cache_root,
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::NoDebt
        );

        let (_fixture, debt_root, debt) = fixture();
        publish(&debt_root, debt).unwrap();
        assert_eq!(
            probe(
                &debt_root,
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::Pending
        );
        assert_eq!(
            probe(
                &debt_root,
                0,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::Unknown,
            "an exhausted listing budget must not report a clear cache root"
        );
        assert_eq!(
            probe(&debt_root, 100, Instant::now()),
            DebtProbe::Unknown,
            "an expired probe must not report a clear cache root"
        );
    }

    #[test]
    fn missing_cache_root_is_clear_only_under_an_observed_real_parent() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        assert_eq!(
            probe(
                &parent.join("missing-cache"),
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::NoDebt
        );
        assert_eq!(
            probe(
                &parent.join("missing-parent/cache"),
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::Unknown
        );

        let alias = parent.join("parent-alias");
        symlink(&parent, &alias).unwrap();
        assert_eq!(
            probe(
                &alias.join("ambiguous-cache"),
                100,
                Instant::now() + std::time::Duration::from_secs(5),
            ),
            DebtProbe::Unknown,
            "a symlinked ancestor cannot establish that the cache root is absent"
        );
    }

    #[test]
    fn debt_witness_is_bounded_canonical_and_never_overwritten() {
        let (_temp, cache_root, debt) = fixture();
        publish(&cache_root, debt.clone()).unwrap();
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);

        let different = RotationDebt::new(
            REPOSITORY,
            "fedcba9876543210fedcba9876543210",
            debt.cache_root.clone(),
            debt.original_store.clone(),
        )
        .unwrap();
        let repeated = publish(&cache_root, different).unwrap();
        assert_eq!(repeated.debt, debt);
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);
    }

    #[test]
    fn no_replace_rename_preserves_source_and_existing_destination() {
        use std::os::fd::AsRawFd;

        let (_temp, cache_root, _) = fixture();
        let source_path = cache_root.join("rename-source");
        let destination_path = cache_root.join("rename-destination");
        fs::write(&source_path, b"source must remain").unwrap();
        fs::write(&destination_path, b"destination must remain").unwrap();

        let root = super::open_cache_root(&cache_root).unwrap();
        let source = super::component("rename-source").unwrap();
        let destination = super::component("rename-destination").unwrap();
        assert!(
            super::rename_noreplace(root.as_raw_fd(), &source, root.as_raw_fd(), &destination,)
                .is_err()
        );

        assert_eq!(fs::read(source_path).unwrap(), b"source must remain");
        assert_eq!(
            fs::read(destination_path).unwrap(),
            b"destination must remain"
        );
    }

    fn write_private(path: &std::path::Path, bytes: &[u8]) {
        use std::os::unix::fs::PermissionsExt;

        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn group_or_world_writable_cache_root_is_refused_without_publication() {
        use std::os::unix::fs::PermissionsExt;

        let (_temp, cache_root, debt) = fixture();
        let previous = fs::metadata(&cache_root).unwrap().permissions();
        fs::set_permissions(&cache_root, fs::Permissions::from_mode(0o777)).unwrap();

        assert!(publish(&cache_root, debt).is_err());
        assert!(fs::read_dir(&cache_root).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(RECORD_PREFIX)
        }));

        fs::set_permissions(&cache_root, previous).unwrap();
    }

    #[test]
    fn complete_scratch_is_atomically_promoted_on_retry() {
        let (_temp, cache_root, debt) = fixture();
        let scratch_path = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}"));
        write_private(&scratch_path, &super::encode(&debt).unwrap());

        let retained = publish(&cache_root, debt.clone()).unwrap();

        assert_eq!(retained.debt, debt);
        assert!(!scratch_path.exists());
        assert_eq!(
            read(&cache_root, REPOSITORY).unwrap().unwrap().debt,
            retained.debt
        );
    }

    #[test]
    fn committed_witness_and_scratch_are_an_ambiguous_state() {
        let (_temp, cache_root, debt) = fixture();
        publish(&cache_root, debt.clone()).unwrap();
        let scratch_path = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}"));
        write_private(&scratch_path, b"{");

        assert!(read(&cache_root, REPOSITORY).is_err());
        assert!(publish(&cache_root, debt).is_err());
        assert!(scratch_path.exists());
    }

    #[test]
    fn scratch_hard_link_is_preserved_without_touching_its_target() {
        let (_temp, cache_root, debt) = fixture();
        let scratch_path = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}"));
        let target = cache_root.join("scratch-target");
        write_private(&target, b"incomplete");
        fs::hard_link(&target, &scratch_path).unwrap();

        assert!(publish(&cache_root, debt).is_err());
        assert!(scratch_path.exists());
        assert_eq!(fs::read(&target).unwrap(), b"incomplete");
    }

    #[test]
    fn incomplete_scratch_is_reclaimed_only_before_rotation_mutates_the_store() {
        let (_temp, cache_root, debt) = fixture();
        let scratch_path = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}"));
        write_private(&scratch_path, b"{");
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());

        let retained = publish(&cache_root, debt.clone()).unwrap();
        assert_eq!(retained.debt, debt);
        assert!(!scratch_path.exists());
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);

        let (_temp, cache_root, debt) = fixture();
        let scratch_path = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}"));
        write_private(&scratch_path, b"{");
        let store = cache_root.join(REPOSITORY);
        let retired = cache_root.join(debt.retired_component());
        fs::rename(&store, &retired).unwrap();

        assert!(publish(&cache_root, debt).is_err());
        assert!(scratch_path.exists(), "ambiguous scratch remains untouched");
    }

    #[test]
    fn clear_refuses_to_forget_retired_payload_or_nonempty_fresh_store() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        let store = cache_root.join(REPOSITORY);
        let retired = cache_root.join(debt.retired_component());
        fs::rename(&store, &retired).unwrap();

        assert!(super::clear_completed(&cache_root, &retained).is_err());
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);
        assert_eq!(fs::read(retired.join("package-index")).unwrap(), b"cached");

        fs::remove_dir_all(&retired).unwrap();
        super::create_fresh_store(&cache_root, &retained).unwrap();
        fs::write(store.join("unexpected"), b"preserve me").unwrap();
        assert!(super::clear_completed(&cache_root, &retained).is_err());
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);
        assert_eq!(fs::read(store.join("unexpected")).unwrap(), b"preserve me");

        fs::remove_file(store.join("unexpected")).unwrap();
        super::clear_completed(&cache_root, &retained).unwrap();
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());
        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(progress.complete);
        assert!(progress.found_debt);
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn retired_store_witness_is_verified_by_the_common_pinned_deleter() {
        use crate::gc::{PinnedTreeRemoval, TreeRemoval};

        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        super::retire_original_store(&cache_root, &retained).unwrap();
        let witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        let retired = cache_root.join(debt.retired_component());
        let pinned = PinnedTreeRemoval::open(&retired).unwrap();
        let object = pinned.object_identity().unwrap();
        let filesystem = pinned.filesystem_identity().unwrap();
        assert!(
            witness
                .matches_pinned_identity(object.device, object.inode, &filesystem)
                .unwrap()
        );

        assert_eq!(
            pinned
                .remove_verified_witness(witness.component().unwrap(), None, |bytes| {
                    witness.validate_bytes(bytes)
                })
                .unwrap(),
            TreeRemoval::Complete
        );
        assert!(!retired.exists());
        assert_eq!(
            super::recovery_step(&cache_root, &debt).unwrap(),
            RecoveryStep::CreateFreshStore
        );
        super::create_fresh_store(&cache_root, &retained).unwrap();
        super::clear_completed(&cache_root, &retained).unwrap();
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());
    }

    #[test]
    fn missing_retired_witness_is_restored_only_after_descriptor_relative_empty_check() {
        use crate::gc::{PinnedTreeRemoval, TreeRemoval};

        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        super::retire_original_store(&cache_root, &retained).unwrap();
        let retired = cache_root.join(debt.retired_component());
        let first_witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();

        // Model the common deleter's crash after its final witness unlink but
        // before rmdir: all payload and the marker are gone, while the exact
        // retired directory inode remains.
        fs::remove_file(retired.join("package-index")).unwrap();
        fs::remove_file(retired.join(first_witness.component().unwrap())).unwrap();
        assert!(fs::read_dir(&retired).unwrap().next().is_none());

        let restored = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        assert_eq!(restored.bytes, super::encode(&debt).unwrap());
        assert!(fs::read_dir(&retired).unwrap().all(|entry| {
            entry.unwrap().file_name().to_string_lossy() == restored.component().unwrap()
        }));
        let pinned = PinnedTreeRemoval::open(&retired).unwrap();
        let object = pinned.object_identity().unwrap();
        let filesystem = pinned.filesystem_identity().unwrap();
        assert!(
            restored
                .matches_pinned_identity(object.device, object.inode, &filesystem)
                .unwrap()
        );
        assert_eq!(
            pinned
                .remove_verified_witness(restored.component().unwrap(), None, |bytes| {
                    restored.validate_bytes(bytes)
                })
                .unwrap(),
            TreeRemoval::Complete
        );
        assert!(!retired.exists());
    }

    #[test]
    fn missing_witness_on_nonempty_retired_store_is_preserved_and_refused() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        super::retire_original_store(&cache_root, &retained).unwrap();
        let retired = cache_root.join(debt.retired_component());
        let witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        fs::remove_file(retired.join(witness.component().unwrap())).unwrap();

        assert!(super::prepare_retired_store_removal(&cache_root, &retained).is_err());
        assert!(!retired.join(witness.component().unwrap()).exists());
        assert_eq!(fs::read(retired.join("package-index")).unwrap(), b"cached");
        assert_eq!(read(&cache_root, REPOSITORY).unwrap().unwrap().debt, debt);
    }

    #[test]
    fn partial_original_tree_witness_scratch_is_rebuilt_on_restart() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        let store = cache_root.join(REPOSITORY);
        let scratch = store.join(
            debt.tree_witness_scratch_component()
                .unwrap()
                .to_string_lossy()
                .as_ref(),
        );
        write_private(&scratch, b"{");

        super::retire_original_store(&cache_root, &retained).unwrap();

        let retired = cache_root.join(debt.retired_component());
        let witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        assert_eq!(witness.bytes, super::encode(&debt).unwrap());
        assert_eq!(fs::read(retired.join("package-index")).unwrap(), b"cached");
        assert!(!retired.join(scratch.file_name().unwrap()).exists());
    }

    #[test]
    fn partial_empty_retired_tree_witness_scratch_is_rebuilt_on_restart() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        super::retire_original_store(&cache_root, &retained).unwrap();
        let retired = cache_root.join(debt.retired_component());
        let first_witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        fs::remove_file(retired.join("package-index")).unwrap();
        fs::remove_file(retired.join(first_witness.component().unwrap())).unwrap();

        let scratch_name = debt.tree_witness_scratch_component().unwrap();
        let scratch_path = retired.join(scratch_name.to_string_lossy().as_ref());
        write_private(&scratch_path, b"{");

        let rebuilt = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();
        assert_eq!(rebuilt.bytes, super::encode(&debt).unwrap());
        assert!(fs::read_dir(&retired).unwrap().all(|entry| {
            entry.unwrap().file_name().to_string_lossy() == rebuilt.component().unwrap()
        }));
    }

    #[test]
    fn retired_root_replacement_after_witness_preparation_fails_identity_check() {
        use crate::gc::PinnedTreeRemoval;

        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        super::retire_original_store(&cache_root, &retained).unwrap();
        let retired = cache_root.join(debt.retired_component());
        let witness = super::prepare_retired_store_removal(&cache_root, &retained).unwrap();

        let displaced = cache_root.join("displaced-retired-cache");
        fs::rename(&retired, &displaced).unwrap();
        fs::create_dir(&retired).unwrap();
        fs::write(retired.join("replacement-content"), b"must remain").unwrap();

        let pinned = PinnedTreeRemoval::open(&retired).unwrap();
        let object = pinned.object_identity().unwrap();
        let filesystem = pinned.filesystem_identity().unwrap();
        assert!(
            !witness
                .matches_pinned_identity(object.device, object.inode, &filesystem)
                .unwrap()
        );
        assert_eq!(
            fs::read(retired.join("replacement-content")).unwrap(),
            b"must remain"
        );
        assert_eq!(
            fs::read(displaced.join("package-index")).unwrap(),
            b"cached"
        );
    }

    #[test]
    fn restart_after_unlink_before_directory_sync_cannot_hide_old_payload() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        let store = cache_root.join(REPOSITORY);
        let retired = cache_root.join(debt.retired_component());
        fs::rename(&store, &retired).unwrap();
        fs::remove_dir_all(&retired).unwrap();
        super::create_fresh_store(&cache_root, &retained).unwrap();

        let injected = super::clear_completed_with_sync(&cache_root, &retained, |_| {
            Err(std::io::Error::other(
                "simulated interruption before directory sync",
            ))
        });
        assert!(injected.is_err());

        // Reopen the cache root as a restarted caller would. No old tree is
        // recoverable or hidden: it was removed before the witness was cleared.
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());
        assert!(!retired.exists());
        assert!(!store.join("package-index").exists());
        assert!(fs::read_dir(&store).unwrap().next().is_none());

        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(progress.complete);
        assert!(progress.found_debt);
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );

        let next_debt = RotationDebt::new(
            REPOSITORY,
            new_transaction_id().as_str(),
            DirectoryIdentity::capture(&cache_root).unwrap(),
            DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        assert_eq!(
            publish(&cache_root, next_debt.clone()).unwrap().debt,
            next_debt
        );
    }

    #[test]
    fn fresh_store_and_retired_deletion_transitions_are_recoverable() {
        let (_temp, cache_root, debt) = fixture();
        let retained = publish(&cache_root, debt.clone()).unwrap();
        let store = cache_root.join(REPOSITORY);
        let retired = cache_root.join(debt.retired_component());
        fs::rename(&store, &retired).unwrap();
        assert_eq!(
            recovery_step(&cache_root, &debt).unwrap(),
            RecoveryStep::RemoveRetiredStore
        );
        fs::remove_dir_all(&retired).unwrap();
        assert_eq!(
            recovery_step(&cache_root, &debt).unwrap(),
            RecoveryStep::CreateFreshStore
        );
        super::create_fresh_store(&cache_root, &retained).unwrap();
        assert_eq!(
            recovery_step(&cache_root, &debt).unwrap(),
            RecoveryStep::ClearCompletedDebt
        );
        super::clear_completed(&cache_root, &retained).unwrap();
        assert!(read(&cache_root, REPOSITORY).unwrap().is_none());
        let progress = recover(
            &cache_root,
            REPOSITORY,
            Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(progress.complete);
        assert!(progress.found_debt);
        assert!(
            super::read_fresh_stage_proof(
                &super::open_cache_root(&cache_root).unwrap(),
                REPOSITORY,
            )
            .unwrap()
            .is_none()
        );
        assert!(fs::read_dir(&cache_root).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".remove-")
        }));
    }

    #[test]
    fn transaction_ids_are_fixed_length_lowercase_hex() {
        let first = new_transaction_id();
        let second = new_transaction_id();
        assert_eq!(first.len(), 32);
        assert!(
            first
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_ne!(first, second);
    }

    #[test]
    fn recovery_classifier_fails_closed_for_ambiguous_or_recreated_data() {
        let (_temp, cache_root, debt) = fixture();
        let original = debt.original_store.clone();
        assert_eq!(
            classify_recovery(&debt, Some(&original), None, false),
            RecoveryStep::RenameOriginalStore
        );
        assert_eq!(
            classify_recovery(&debt, None, Some(&original), false),
            RecoveryStep::RemoveRetiredStore
        );
        assert_eq!(
            classify_recovery(&debt, None, None, false),
            RecoveryStep::CreateFreshStore
        );

        let fresh_path = cache_root.join(REPOSITORY);
        fs::rename(&fresh_path, cache_root.join("original")).unwrap();
        fs::create_dir(&fresh_path).unwrap();
        let fresh = DirectoryIdentity::capture(&fresh_path).unwrap();
        assert_eq!(
            classify_recovery(&debt, Some(&fresh), None, true),
            RecoveryStep::ClearCompletedDebt
        );
        fs::write(fresh_path.join("unexpected"), b"preserve me").unwrap();
        assert_eq!(
            classify_recovery(&debt, Some(&fresh), None, false),
            RecoveryStep::Conflict
        );

        let mut foreign_fsid = fresh.filesystem_id.clone();
        let replacement = if &foreign_fsid[..2] == "00" {
            "01"
        } else {
            "00"
        };
        foreign_fsid.replace_range(0..2, replacement);
        let foreign = DirectoryIdentity {
            device: fresh.device,
            inode: fresh.inode,
            filesystem_id: foreign_fsid,
        };
        assert_eq!(
            classify_recovery(&debt, Some(&foreign), None, true),
            RecoveryStep::Conflict
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_rejects_hard_links_and_group_or_world_accessible_witnesses() {
        use std::os::unix::fs::PermissionsExt;

        let (_temp, cache_root, debt) = fixture();
        let record = cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}.json"));
        let target = cache_root.join("outside");
        write_private(&target, b"keep");
        fs::hard_link(&target, &record).unwrap();
        assert!(read(&cache_root, REPOSITORY).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        fs::remove_file(&record).unwrap();

        write_private(&record, &super::encode(&debt).unwrap());
        fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&cache_root, REPOSITORY).is_err());
        assert_eq!(fs::read(&record).unwrap(), super::encode(&debt).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn read_rejects_symlink_and_oversized_debt_without_following_it() {
        use std::os::unix::fs::symlink;

        let (_temp, cache_root, debt) = fixture();
        let record_name = format!("{RECORD_PREFIX}{REPOSITORY}.json");
        let target = cache_root.join("outside");
        fs::write(&target, b"keep").unwrap();
        symlink(&target, cache_root.join(&record_name)).unwrap();
        assert!(read(&cache_root, REPOSITORY).is_err());
        assert_eq!(fs::read(target).unwrap(), b"keep");

        fs::remove_file(cache_root.join(record_name)).unwrap();
        write_private(
            &cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}.json")),
            &vec![b'x'; 8193],
        );
        assert!(read(&cache_root, REPOSITORY).is_err());
        assert_eq!(debt.repository, REPOSITORY);
    }

    #[test]
    fn cache_root_capture_is_read_only_and_writable_init_binds_a_nonce_child() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = temporary.path().canonicalize().unwrap();
        let root = temporary_root.as_path().join("separate-cache");
        fs::create_dir(&root).unwrap();
        let captured = super::capture_preparation_cache_root(&root).unwrap();
        assert!(matches!(
            captured.state,
            super::PreparationCacheRootCaptureState::Uninitialized
        ));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let root_identity = captured.identity.clone();

        let initialized =
            initialize_test_cache_root(&root, &root_identity, &captured.directory, || Ok(false))
                .unwrap();
        assert_eq!(initialized.root_identity, root_identity);
        assert_eq!(initialized.nonce.len(), 64);
        let child = root.join(format!(".aethyme-preparation-cache-{}", initialized.nonce));
        assert!(child.is_dir());
        assert!(root.join(".aethyme-preparation-cache-root-v2").is_file());
        assert!(root.join(".aethyme-preparation-cache-root.lock").is_file());

        let reopened = super::capture_preparation_cache_root(&root).unwrap();
        match reopened.state {
            super::PreparationCacheRootCaptureState::Marked {
                coordinator_db_path: _,
                nonce,
                cache_root_identity,
            } => {
                assert_eq!(nonce, initialized.nonce);
                assert_eq!(
                    cache_root_identity,
                    Some(initialized.cache_root_identity.clone())
                );
            }
            super::PreparationCacheRootCaptureState::Uninitialized => {
                panic!("writable initialization must publish a marker")
            }
        }
        let retried =
            initialize_test_cache_root(&root, &root_identity, &captured.directory, || {
                panic!("fully initialized root must not probe debt")
            })
            .unwrap();
        assert_eq!(retried, initialized);

        // Finder can add this file after initialization. It must not move
        // the cache to another volume, while unknown entries and symlinks
        // remain refusals.
        let finder_metadata = root.join(".DS_Store");
        fs::write(&finder_metadata, b"finder").unwrap();
        assert!(super::capture_preparation_cache_root(&root).is_ok());
        assert!(
            initialize_test_cache_root(&root, &root_identity, &captured.directory, || panic!(
                "fully initialized root must not probe debt"
            ),)
            .is_ok()
        );
        let unknown = root.join("keep-me");
        fs::write(&unknown, b"unowned").unwrap();
        assert!(super::capture_preparation_cache_root(&root).is_err());
        fs::remove_file(&unknown).unwrap();
        fs::remove_file(&finder_metadata).unwrap();
        std::os::unix::fs::symlink(&child, &finder_metadata).unwrap();
        assert!(super::capture_preparation_cache_root(&root).is_err());
    }

    #[test]
    fn cache_root_initialization_refuses_unowned_entries_and_prior_journal_rows() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = temporary.path().canonicalize().unwrap();
        let unowned_root = temporary_root.as_path().join("unowned-cache");
        fs::create_dir(&unowned_root).unwrap();
        let capture = super::capture_preparation_cache_root(&unowned_root).unwrap();
        let identity = capture.identity.clone();
        let payload = unowned_root.join("keep-me");
        fs::write(&payload, b"unowned bytes").unwrap();
        assert!(
            initialize_test_cache_root(&unowned_root, &identity, &capture.directory, || Ok(false),)
                .is_err()
        );
        assert_eq!(fs::read(&payload).unwrap(), b"unowned bytes");
        assert!(
            !unowned_root
                .join(".aethyme-preparation-cache-root-v2")
                .exists()
        );
        assert_eq!(fs::read_dir(&unowned_root).unwrap().count(), 2);

        let journal_root = temporary_root.as_path().join("journal-cache");
        fs::create_dir(&journal_root).unwrap();
        let journal_capture = super::capture_preparation_cache_root(&journal_root).unwrap();
        let journal_identity = journal_capture.identity.clone();
        assert!(
            initialize_test_cache_root(
                &journal_root,
                &journal_identity,
                &journal_capture.directory,
                || Ok(true),
            )
            .is_err()
        );
        assert!(
            !journal_root
                .join(".aethyme-preparation-cache-root-v2")
                .exists()
        );
        assert_eq!(fs::read_dir(&journal_root).unwrap().count(), 1);
        assert!(matches!(
            super::capture_preparation_cache_root(&journal_root)
                .unwrap()
                .state,
            super::PreparationCacheRootCaptureState::Uninitialized
        ));
    }

    #[test]
    fn missing_nonce_child_is_completed_only_after_journal_preflight() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = temporary.path().canonicalize().unwrap();
        let root = temporary_root.as_path().join("cache-root");
        fs::create_dir(&root).unwrap();
        let captured = super::capture_preparation_cache_root(&root).unwrap();
        let identity = captured.identity.clone();
        let initialized =
            initialize_test_cache_root(&root, &identity, &captured.directory, || Ok(false))
                .unwrap();
        let child = root.join(format!(".aethyme-preparation-cache-{}", initialized.nonce));
        fs::remove_dir(&child).unwrap();
        let marker_before = fs::read(root.join(".aethyme-preparation-cache-root-v2")).unwrap();
        match super::capture_preparation_cache_root(&root).unwrap().state {
            super::PreparationCacheRootCaptureState::Marked {
                coordinator_db_path: _,
                nonce,
                cache_root_identity,
            } => {
                assert_eq!(nonce, initialized.nonce);
                assert_eq!(cache_root_identity, None);
            }
            super::PreparationCacheRootCaptureState::Uninitialized => {
                panic!("the committed marker remains authoritative")
            }
        }
        assert!(
            initialize_test_cache_root(&root, &identity, &captured.directory, || Ok(true),)
                .is_err()
        );
        assert!(!child.exists());
        assert_eq!(
            fs::read(root.join(".aethyme-preparation-cache-root-v2")).unwrap(),
            marker_before
        );
        let completed =
            initialize_test_cache_root(&root, &identity, &captured.directory, || Ok(false))
                .unwrap();
        assert_eq!(completed.nonce, initialized.nonce);
        assert!(child.is_dir());
    }

    fn rewrite_root_marker(root: &Path, rewrite: impl Fn(&mut serde_json::Value)) {
        let path = root.join(".aethyme-preparation-cache-root-v2");
        let mut marker: super::PreparationCacheRootMarker =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut identity = serde_json::to_value(&marker.root_identity).unwrap();
        rewrite(&mut identity);
        marker.root_identity = serde_json::from_value(identity).unwrap();
        fs::write(&path, serde_json::to_vec(&marker).unwrap()).unwrap();
    }

    fn initialized_cache_root(temporary: &tempfile::TempDir) -> (std::path::PathBuf, String) {
        let root = temporary.path().canonicalize().unwrap().join("cache");
        fs::create_dir(&root).unwrap();
        let captured = super::capture_preparation_cache_root(&root).unwrap();
        let initialized =
            initialize_test_cache_root(&root, &captured.identity, &captured.directory, || {
                Ok(false)
            })
            .unwrap();
        (root, initialized.nonce)
    }

    #[test]
    fn cache_root_marker_survives_a_renumbered_mount() {
        let temporary = tempfile::tempdir().unwrap();
        let (root, nonce) = initialized_cache_root(&temporary);
        rewrite_root_marker(&root, |identity| {
            identity["device"] = (identity["device"].as_u64().unwrap() + 4).into();
            identity["filesystem_id"] = "00000000ffffffff".into();
        });
        match super::capture_preparation_cache_root(&root).unwrap().state {
            super::PreparationCacheRootCaptureState::Marked { nonce: read, .. } => {
                assert_eq!(read, nonce);
            }
            state => panic!("unexpected state: {state:?}"),
        }
    }

    #[test]
    fn cache_root_marker_copied_from_another_directory_is_still_refused() {
        let temporary = tempfile::tempdir().unwrap();
        let (root, _) = initialized_cache_root(&temporary);
        rewrite_root_marker(&root, |identity| {
            identity["inode"] = (identity["inode"].as_u64().unwrap() + 1).into();
        });
        let error = super::capture_preparation_cache_root(&root).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match its pinned directory"),
            "{error}"
        );
    }

    #[test]
    fn cache_root_capture_rejects_partial_marker_and_root_replacement() {
        let temporary = tempfile::tempdir().unwrap();
        let temporary_root = temporary.path().canonicalize().unwrap();
        let malformed_root = temporary_root.as_path().join("malformed-cache");
        fs::create_dir(&malformed_root).unwrap();
        fs::write(
            malformed_root.join(".aethyme-preparation-cache-root-v2"),
            b"{partial",
        )
        .unwrap();
        assert!(super::capture_preparation_cache_root(&malformed_root).is_err());
        assert_eq!(
            fs::read(malformed_root.join(".aethyme-preparation-cache-root-v2")).unwrap(),
            b"{partial"
        );

        let root = temporary_root.as_path().join("replaceable-cache");
        fs::create_dir(&root).unwrap();
        let captured = super::capture_preparation_cache_root(&root).unwrap();
        let identity = captured.identity.clone();
        let old_root = temporary_root.as_path().join("old-cache");
        fs::rename(&root, &old_root).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(
            initialize_test_cache_root(&root, &identity, &captured.directory, || Ok(false),)
                .is_err()
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&old_root).unwrap().count(), 0);
    }
}

#[cfg(test)]
mod root_volume_reproof_tests {
    use super::{
        DirectoryIdentity, PREPARATION_ROOT_MARKER, PREPARATION_ROOT_MARKER_SCHEMA,
        PREPARATION_ROOT_MARKER_VERSION, PreparationCacheRootMarker, ROOT_REPROOF_LEGACY_MARKER,
        ROOT_REPROOF_REFUSED, ROOT_REPROOF_VOLUME_UUID, RootMarkerEvidence,
        exact_root_volume_decision, reconcile_journal_root_volume, renumbered_root_decision,
    };
    use crate::preparation::rotation_journal;
    use std::path::{Path, PathBuf};

    const REPOSITORY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const NONCE: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
    const LIVE_VOLUME: [u8; 16] = [0x7f; 16];
    const COORDINATOR: &str = "/state/host-resources.db";

    fn identity(device: u64, inode: u64, filesystem_id: &str) -> DirectoryIdentity {
        DirectoryIdentity {
            device,
            inode,
            filesystem_id: filesystem_id.into(),
        }
    }

    /// A journal row saved while the drive had slot 45; it is now slot 41.
    fn renumbered() -> (DirectoryIdentity, DirectoryIdentity, RootMarkerEvidence) {
        (
            identity(45, 839, "1d00"),
            identity(41, 839, "1900"),
            RootMarkerEvidence {
                saved_parent: identity(45, 836, "1d00"),
                live_parent: identity(41, 836, "1900"),
                coordinator_db_path: PathBuf::from(COORDINATOR),
            },
        )
    }

    fn decide(
        saved: &DirectoryIdentity,
        live: &DirectoryIdentity,
        debt_rows: i64,
        live_volume: Option<[u8; 16]>,
        marker: Option<&RootMarkerEvidence>,
    ) -> Result<&'static str, &'static str> {
        renumbered_root_decision(
            saved,
            live,
            debt_rows,
            None,
            live_volume,
            marker,
            Path::new(COORDINATOR),
        )
    }

    #[test]
    fn legacy_marker_rule_proves_a_renumbered_root() {
        let (saved, live, marker) = renumbered();
        assert_eq!(
            decide(&saved, &live, 0, Some(LIVE_VOLUME), Some(&marker)),
            Ok(ROOT_REPROOF_LEGACY_MARKER)
        );
    }

    /// Each condition of the rule is necessary: breaking any one refuses.
    #[test]
    fn every_condition_of_the_root_reproof_is_required() {
        let (saved, live, marker) = renumbered();
        assert_eq!(
            decide(&saved, &live, 0, None, Some(&marker)),
            Err("the live volume UUID is unknown")
        );
        let mut moved = live.clone();
        moved.inode += 1;
        assert_eq!(
            decide(&saved, &moved, 0, Some(LIVE_VOLUME), Some(&marker)),
            Err("the cache root inode differs")
        );
        assert_eq!(
            decide(&saved, &live, 1, Some(LIVE_VOLUME), Some(&marker)),
            Err("rotation debt rows are pending and name the old identity")
        );
        assert_eq!(
            decide(&saved, &live, 0, Some(LIVE_VOLUME), None),
            Err("no parent root marker names this cache root")
        );
        let mut other_coordinator = marker.clone();
        other_coordinator.coordinator_db_path = PathBuf::from("/other/host-resources.db");
        assert_eq!(
            decide(
                &saved,
                &live,
                0,
                Some(LIVE_VOLUME),
                Some(&other_coordinator)
            ),
            Err("the parent root marker names another coordinator database")
        );
        let mut other_slot = marker.clone();
        other_slot.saved_parent.device += 1;
        assert_eq!(
            decide(&saved, &live, 0, Some(LIVE_VOLUME), Some(&other_slot)),
            Err(
                "the parent root marker and the journal row were saved under different disk slots or filesystems"
            )
        );
        let mut split = marker;
        split.live_parent.filesystem_id = "2200".into();
        assert_eq!(
            decide(&saved, &live, 0, Some(LIVE_VOLUME), Some(&split)),
            Err("the parent directory and the cache root are on different filesystems")
        );
    }

    #[test]
    fn a_recorded_volume_uuid_proves_the_root_without_a_marker() {
        let (saved, live, _) = renumbered();
        assert_eq!(
            renumbered_root_decision(
                &saved,
                &live,
                0,
                Some(LIVE_VOLUME),
                Some(LIVE_VOLUME),
                None,
                Path::new(COORDINATOR)
            ),
            Ok(ROOT_REPROOF_VOLUME_UUID)
        );
    }

    /// Once a volume UUID is recorded, a different volume at the same path
    /// with equal inode numbers is refused, even when it carries a copy of
    /// the marker. Without a recorded UUID, rule (b) cannot tell a copied
    /// marker apart; that known limit is documented.
    #[test]
    fn a_recorded_uuid_refuses_another_volume_even_with_a_copied_marker() {
        let (saved, live, marker) = renumbered();
        assert_eq!(
            renumbered_root_decision(
                &saved,
                &live,
                0,
                Some([0x11; 16]),
                Some(LIVE_VOLUME),
                Some(&marker),
                Path::new(COORDINATOR)
            ),
            Err("the volume UUID recorded for this root differs from the live volume")
        );
    }

    /// An exact identity match is not enough once a UUID is recorded: a
    /// different disk at the same slot can show the same device, filesystem
    /// ID and inode number.
    #[test]
    fn an_exact_match_must_also_match_a_recorded_volume_uuid() {
        assert_eq!(
            exact_root_volume_decision(Some([0x11; 16]), Some(LIVE_VOLUME)),
            Err("the volume UUID recorded for this root differs from the live volume")
        );
        assert_eq!(
            exact_root_volume_decision(Some(LIVE_VOLUME), Some(LIVE_VOLUME)),
            Ok(())
        );
        assert_eq!(exact_root_volume_decision(None, Some(LIVE_VOLUME)), Ok(()));
        assert_eq!(exact_root_volume_decision(Some([0x11; 16]), None), Ok(()));
    }

    struct Fixture {
        _directory: tempfile::TempDir,
        resource_db: PathBuf,
        parent: PathBuf,
        cache_root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let base = directory.path().canonicalize().unwrap();
            let parent = base.join("placement");
            std::fs::create_dir(&parent).unwrap();
            let cache_root = parent.join(format!(".aethyme-preparation-cache-{NONCE}"));
            std::fs::create_dir(&cache_root).unwrap();
            Self {
                resource_db: base.join("host-resources.db"),
                _directory: directory,
                parent,
                cache_root,
            }
        }

        /// Write the parent marker as if saved under `device_delta` more.
        fn write_marker(&self, device_delta: u64) {
            let mut root_identity = DirectoryIdentity::capture(&self.parent).unwrap();
            root_identity.device += device_delta;
            let marker = PreparationCacheRootMarker {
                schema: PREPARATION_ROOT_MARKER_SCHEMA.into(),
                version: PREPARATION_ROOT_MARKER_VERSION,
                root_path: self.parent.clone(),
                root_identity,
                coordinator_db_path: self.resource_db.clone(),
                nonce: NONCE.into(),
            };
            // Real markers are private, owner-only files; the reader insists.
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.parent.join(PREPARATION_ROOT_MARKER))
                .unwrap()
                .write_all(&serde_json::to_vec(&marker).unwrap())
                .unwrap();
        }

        /// A journal row saved under `device_delta` more, with every lap
        /// counter unsettled but no debt rows left: the stalled shape.
        fn stalled_row(&self, device_delta: u64) -> (Vec<u8>, Vec<u8>) {
            let live = DirectoryIdentity::capture(&self.cache_root).unwrap();
            let mut saved = live.clone();
            saved.device += device_delta;
            let saved = saved.encode().unwrap();
            let payload = b"debt-payload";
            rotation_journal::publish(
                &self.resource_db,
                &self.cache_root,
                &saved,
                REPOSITORY,
                payload,
            )
            .unwrap();
            rotation_journal::record_fresh_store_identity(
                &self.resource_db,
                &self.cache_root,
                &saved,
                REPOSITORY,
                payload,
                b"fresh-store",
            )
            .unwrap();
            rotation_journal::complete_verified(
                &self.resource_db,
                &self.cache_root,
                &saved,
                REPOSITORY,
                payload,
                b"fresh-store",
            )
            .unwrap();
            let state = rotation_journal::root_volume_state(&self.resource_db, &self.cache_root)
                .unwrap()
                .unwrap();
            assert!(!state.clean, "the fixture must be the unsettled shape");
            assert_eq!(state.debt_rows, 0);
            (saved, live.encode().unwrap())
        }

        fn reconcile(&self) -> std::io::Result<()> {
            let live = DirectoryIdentity::capture(&self.cache_root).unwrap();
            reconcile_journal_root_volume(
                &self.cache_root,
                &self.resource_db,
                &live,
                &live.encode().unwrap(),
            )
            .map(|pending| {
                assert_eq!(pending, None, "these fixtures leave no debt rows pending");
            })
        }
    }

    fn load(fixture: &Fixture, identity: &[u8]) -> std::io::Result<()> {
        rotation_journal::load_record(
            &fixture.resource_db,
            &fixture.cache_root,
            identity,
            REPOSITORY,
        )
        .map(|_| ())
    }

    fn assert_refused(result: std::io::Result<()>, condition: &str) {
        let error = result.unwrap_err().to_string();
        assert!(error.contains(ROOT_REPROOF_REFUSED), "{error}");
        assert!(error.contains(condition), "{error}");
    }

    #[test]
    fn a_renumbered_stalled_root_resumes_through_its_marker() {
        let fixture = Fixture::new();
        fixture.write_marker(4);
        let (saved, live) = fixture.stalled_row(4);
        assert!(load(&fixture, &live).is_err(), "today's comparison stalls");

        let result = fixture.reconcile();
        if cfg!(target_os = "macos") {
            result.unwrap();
            load(&fixture, &live).unwrap();
            assert!(load(&fixture, &saved).is_err());
            let state =
                rotation_journal::root_volume_state(&fixture.resource_db, &fixture.cache_root)
                    .unwrap()
                    .unwrap();
            assert_eq!(state.saved_identity, live);
            assert!(!state.clean, "lap counters are kept, not reset");
            assert!(state.bound_volume.is_some());
            // With the binding recorded, a repeat pass needs no marker.
            std::fs::remove_file(fixture.parent.join(PREPARATION_ROOT_MARKER)).unwrap();
            fixture.reconcile().unwrap();
        } else {
            // No stable volume identifier: the exact comparison stays.
            assert_refused(result, "the live volume UUID is unknown");
            assert!(load(&fixture, &live).is_err());
        }
    }

    #[test]
    fn a_renumbered_root_without_its_marker_stays_stalled() {
        let fixture = Fixture::new();
        let (_, live) = fixture.stalled_row(4);
        let expected = if cfg!(target_os = "macos") {
            "no parent root marker names this cache root"
        } else {
            "the live volume UUID is unknown"
        };
        assert_refused(fixture.reconcile(), expected);
        assert!(load(&fixture, &live).is_err());
    }

    #[test]
    fn a_marker_saved_under_another_disk_slot_does_not_prove_the_root() {
        let fixture = Fixture::new();
        fixture.write_marker(9);
        let (_, live) = fixture.stalled_row(4);
        let expected = if cfg!(target_os = "macos") {
            "the parent root marker and the journal row were saved under different disk slots or filesystems"
        } else {
            "the live volume UUID is unknown"
        };
        assert_refused(fixture.reconcile(), expected);
        assert!(load(&fixture, &live).is_err());
    }

    #[test]
    fn an_exact_root_gains_a_volume_binding_only_where_one_is_known() {
        let fixture = Fixture::new();
        let (_, live) = fixture.stalled_row(0);
        fixture.reconcile().unwrap();
        let state = rotation_journal::root_volume_state(&fixture.resource_db, &fixture.cache_root)
            .unwrap()
            .unwrap();
        assert_eq!(state.saved_identity, live);
        assert_eq!(state.bound_volume.is_some(), cfg!(target_os = "macos"));
    }

    /// A row that matches the live root exactly but whose recorded volume UUID
    /// names another volume is refused where the live UUID is known.
    #[test]
    fn an_exact_root_on_another_volume_is_refused() {
        let fixture = Fixture::new();
        let (saved, _) = fixture.stalled_row(0);
        assert!(
            rotation_journal::bind_root_volume(
                &fixture.resource_db,
                &fixture.cache_root,
                &saved,
                &saved,
                [0x11; 16],
                rotation_journal::ROOT_VOLUME_OBSERVED,
                1,
            )
            .unwrap()
        );
        let result = fixture.reconcile();
        if cfg!(target_os = "macos") {
            assert_refused(
                result,
                "the volume UUID recorded for this root differs from the live volume",
            );
        } else {
            // No live UUID: the exact identity match decides, as before.
            result.unwrap();
        }
    }
}

/// Debt payloads and in-cache sidecars saved before a device renumber. Every
/// fixture renumbers every object it records (cache root, original store,
/// staged replacement, journal root row and fresh-store identity), the way a
/// remount in another disk slot does, and keeps their inode numbers.
#[cfg(test)]
mod debt_volume_reproof_tests {
    use super::*;
    use crate::preparation::rotation_journal;
    use std::collections::BTreeMap;

    const REPOSITORY: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    const TRANSACTION: &str = "fedcba9876543210fedcba9876543210";
    const NONCE: &str = "3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";
    const OTHER_VOLUME: [u8; 16] = [0x11; 16];
    /// Stands in for a UUID where the platform reports none.
    const PLACEHOLDER_VOLUME: [u8; 16] = [0x42; 16];
    const COORDINATOR: &str = "/state/host-resources.db";

    /// The identity `live` had under another disk slot: a new device number
    /// and filesystem ID, the same inode.
    fn renumber(live: &DirectoryIdentity) -> DirectoryIdentity {
        let filesystem_id = if live.filesystem_id == "00000000ffffffff" {
            "11111111eeeeeeee"
        } else {
            "00000000ffffffff"
        };
        DirectoryIdentity {
            device: live.device.wrapping_add(4),
            inode: live.inode,
            filesystem_id: filesystem_id.into(),
        }
    }

    fn identity(device: u64, inode: u64, filesystem_id: &str) -> DirectoryIdentity {
        DirectoryIdentity {
            device,
            inode,
            filesystem_id: filesystem_id.into(),
        }
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn live_volume(path: &Path) -> Option<[u8; 16]> {
        let identity = DirectoryIdentity::capture(path).unwrap();
        crate::volume_identity::volume_identity(path, identity.device, identity.inode).uuid()
    }

    // ---- The decision, one guard at a time ----------------------------------

    fn saved_and_live() -> (DirectoryIdentity, DirectoryIdentity) {
        (identity(45, 839, "1d00"), identity(41, 839, "1900"))
    }

    fn marker_evidence() -> RootMarkerEvidence {
        RootMarkerEvidence {
            saved_parent: identity(45, 836, "1d00"),
            live_parent: identity(41, 836, "1900"),
            coordinator_db_path: PathBuf::from(COORDINATOR),
        }
    }

    fn decide(
        saved: &DirectoryIdentity,
        debt_volume: Option<[u8; 16]>,
        root_volume: Option<[u8; 16]>,
        live_volume: Option<[u8; 16]>,
        marker: Option<&RootMarkerEvidence>,
    ) -> Result<&'static str, &'static str> {
        let (_, live) = saved_and_live();
        renumbered_debt_decision(
            saved,
            &live,
            debt_volume,
            root_volume,
            live_volume,
            marker,
            Path::new(COORDINATOR),
        )
    }

    #[test]
    fn a_recorded_debt_uuid_proves_the_renumbered_debt() {
        let (saved, _) = saved_and_live();
        assert_eq!(
            decide(
                &saved,
                Some(PLACEHOLDER_VOLUME),
                None,
                Some(PLACEHOLDER_VOLUME),
                None
            ),
            Ok(DEBT_REPROOF_VOLUME_UUID)
        );
    }

    /// A debt UUID naming another volume refuses even when the root binding
    /// and the marker would both accept: a newer binding is never overruled.
    #[test]
    fn a_recorded_debt_uuid_naming_another_volume_refuses_outright() {
        let (saved, _) = saved_and_live();
        let marker = marker_evidence();
        assert_eq!(
            decide(
                &saved,
                Some(OTHER_VOLUME),
                Some(PLACEHOLDER_VOLUME),
                Some(PLACEHOLDER_VOLUME),
                Some(&marker)
            ),
            Err(DEBT_VOLUME_DIFFERS)
        );
    }

    #[test]
    fn a_legacy_debt_is_proven_by_the_root_binding_of_its_saved_identity() {
        let (saved, _) = saved_and_live();
        assert_eq!(
            decide(
                &saved,
                None,
                Some(PLACEHOLDER_VOLUME),
                Some(PLACEHOLDER_VOLUME),
                None
            ),
            Ok(DEBT_REPROOF_ROOT_BINDING)
        );
        let marker = marker_evidence();
        assert_eq!(
            decide(
                &saved,
                None,
                Some(OTHER_VOLUME),
                Some(PLACEHOLDER_VOLUME),
                Some(&marker)
            ),
            Err(ROOT_VOLUME_DIFFERS)
        );
    }

    /// A legacy debt with no recorded UUID at all falls back to the root
    /// marker rule, and is refused without a marker.
    #[test]
    fn a_legacy_debt_without_any_uuid_needs_the_root_marker() {
        let (saved, _) = saved_and_live();
        let marker = marker_evidence();
        assert_eq!(
            decide(&saved, None, None, Some(PLACEHOLDER_VOLUME), Some(&marker)),
            Ok(ROOT_REPROOF_LEGACY_MARKER)
        );
        assert_eq!(
            decide(&saved, None, None, Some(PLACEHOLDER_VOLUME), None),
            Err(NO_ROOT_MARKER)
        );
        let mut other_slot = marker;
        other_slot.saved_parent.device += 1;
        assert_eq!(
            decide(
                &saved,
                None,
                None,
                Some(PLACEHOLDER_VOLUME),
                Some(&other_slot)
            ),
            Err(MARKER_OTHER_SLOT)
        );
    }

    #[test]
    fn a_changed_cache_root_inode_refuses_even_with_a_matching_uuid() {
        let (mut saved, _) = saved_and_live();
        saved.inode += 1;
        assert_eq!(
            decide(
                &saved,
                Some(PLACEHOLDER_VOLUME),
                None,
                Some(PLACEHOLDER_VOLUME),
                None
            ),
            Err(ROOT_INODE_DIFFERS)
        );
    }

    /// Where no stable volume identifier exists, nothing is re-proven and the
    /// exact device comparison stays, whatever was recorded.
    #[test]
    fn an_unknown_live_volume_keeps_the_exact_comparison() {
        let (saved, _) = saved_and_live();
        let marker = marker_evidence();
        assert_eq!(
            decide(
                &saved,
                Some(PLACEHOLDER_VOLUME),
                Some(PLACEHOLDER_VOLUME),
                None,
                Some(&marker)
            ),
            Err(LIVE_VOLUME_UNKNOWN)
        );
    }

    #[test]
    fn every_refusal_condition_has_its_own_counter() {
        let conditions = [
            LIVE_VOLUME_UNKNOWN,
            ROOT_INODE_DIFFERS,
            DEBT_VOLUME_DIFFERS,
            ROOT_VOLUME_DIFFERS,
            NO_ROOT_MARKER,
            MARKER_OTHER_COORDINATOR,
            MARKER_OTHER_SLOT,
            MARKER_SPLIT_FILESYSTEM,
            UNPROVEN_RECORD,
        ];
        let counters: BTreeSet<&str> = conditions
            .iter()
            .map(|condition| debt_refusal_counter(condition))
            .collect();
        assert_eq!(counters.len(), conditions.len());
        assert!(!counters.contains("preparation_rotation_debt_volume_refused_other"));
    }

    fn proven(volume: RenumberedVolume) -> VolumeProof {
        VolumeProof {
            renumbered: Some(volume),
            unproven: None,
        }
    }

    fn no_proof_is_active() -> bool {
        VOLUME_PROOF.with(|proof| *proof.borrow() == VolumeProof::default())
    }

    /// The scope equates exactly the proven keys, in both directions, still
    /// requires equal inodes, never another key, and ends with the scope.
    #[test]
    fn a_proven_renumber_equates_exactly_two_filesystem_keys_for_its_scope() {
        let (saved, live) = saved_and_live();
        let third = identity(52, 839, "2200");
        assert!(!saved.same_directory(&live));
        {
            let _scope = RenumberedVolumeScope::enter(proven(RenumberedVolume::new(&saved, &live)));
            assert!(saved.same_directory(&live));
            assert!(live.same_directory(&saved));
            assert!(saved.same_filesystem(&identity(41, 7, "1900")));
            assert!(!saved.same_directory(&identity(41, 840, "1900")));
            assert!(!saved.same_filesystem(&third));
            assert!(!live.same_filesystem(&third));
            assert!(!saved.same_filesystem(&identity(41, 839, "1d00")));
        }
        assert!(!saved.same_directory(&live));
        assert!(no_proof_is_active());
    }

    /// A key recorded under the same volume UUID by an earlier re-proven
    /// recovery (records written there carry it) is equated too, so a
    /// second renumber before the debt completes does not strand them.
    #[test]
    fn a_key_recorded_under_the_live_uuid_is_equated_after_a_second_renumber() {
        let (saved, _) = saved_and_live();
        let first_live = identity(41, 900, "1900");
        let second_live = identity(48, 900, "2400");
        let volume = RenumberedVolume::new(&saved, &second_live);
        {
            let _scope = RenumberedVolumeScope::enter(proven(volume.clone()));
            assert!(!first_live.same_directory(&second_live));
        }
        let _scope = RenumberedVolumeScope::enter(proven(volume.with_key((41, "1900".into()))));
        assert!(first_live.same_directory(&second_live));
        assert!(!identity(52, 900, "2200").same_directory(&second_live));
    }

    #[test]
    fn nested_scopes_restore_the_enclosing_proof() {
        let (saved, live) = saved_and_live();
        let outer = proven(RenumberedVolume::new(&saved, &live));
        let inner = VolumeProof {
            renumbered: None,
            unproven: Some(NO_ROOT_MARKER),
        };
        {
            let _outer = RenumberedVolumeScope::enter(outer.clone());
            {
                let _inner = RenumberedVolumeScope::enter(inner);
                assert!(!saved.same_directory(&live));
            }
            assert!(saved.same_directory(&live));
            assert_eq!(VOLUME_PROOF.with(|proof| proof.borrow().clone()), outer);
        }
        assert!(no_proof_is_active());
    }

    // ---- Recovery over renumbered records ------------------------------------

    struct Renumbered {
        _directory: tempfile::TempDir,
        resource_db: PathBuf,
        parent: PathBuf,
        cache_root: PathBuf,
        store: PathBuf,
        saved_root: Vec<u8>,
        payload: Vec<u8>,
        live_volume: Option<[u8; 16]>,
        /// The key the stage proof was written under when it differs from
        /// the debt's (a recovery after a first renumber wrote it).
        intermediate_key: String,
    }

    impl Renumbered {
        /// A rotation interrupted before the original store was retired, with
        /// every record saved under another disk slot. `root_inode_delta`
        /// also moves the saved cache-root inode.
        fn new(root_inode_delta: u64) -> Self {
            Self::build(root_inode_delta, false)
        }

        /// As [`Self::new`], but the stage proof was written by a recovery
        /// that ran after a first renumber, under that intermediate key, and
        /// the volume has been renumbered again since.
        fn with_stage_renumbered_twice() -> Self {
            Self::build(0, true)
        }

        fn build(root_inode_delta: u64, stage_twice: bool) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let base = directory.path().canonicalize().unwrap();
            let parent = base.join("placement");
            std::fs::create_dir(&parent).unwrap();
            let cache_root = parent.join(format!(".aethyme-preparation-cache-{NONCE}"));
            std::fs::create_dir(&cache_root).unwrap();
            let store = cache_root.join(REPOSITORY);
            std::fs::create_dir(&store).unwrap();
            std::fs::write(store.join("package-index"), b"cached").unwrap();
            let stage = cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}"));
            std::fs::create_dir(&stage).unwrap();
            let resource_db = base.join("host-resources.db");

            let live_root = DirectoryIdentity::capture(&cache_root).unwrap();
            let mut saved_root = renumber(&live_root);
            saved_root.inode += root_inode_delta;
            let saved_store = renumber(&DirectoryIdentity::capture(&store).unwrap());
            let live_stage = DirectoryIdentity::capture(&stage).unwrap();
            let saved_stage = if stage_twice {
                identity(
                    live_stage.device.wrapping_add(8),
                    live_stage.inode,
                    "22222222dddddddd",
                )
            } else {
                renumber(&live_stage)
            };
            let intermediate_key = filesystem_key_text(&saved_stage);
            assert!(!saved_root.same_filesystem(&live_root));

            let debt = RotationDebt::new(REPOSITORY, TRANSACTION, saved_root.clone(), saved_store)
                .unwrap();
            let payload = encode(&debt).unwrap();
            let saved_root_bytes = saved_root.encode().unwrap();
            rotation_journal::publish(
                &resource_db,
                &cache_root,
                &saved_root_bytes,
                REPOSITORY,
                &payload,
            )
            .unwrap();
            write_private(
                &cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}.json")),
                &payload,
            );
            write_private(
                &store.join(format!("{RECORD_PREFIX}{REPOSITORY}-{TRANSACTION}.witness")),
                &payload,
            );
            let intent = FreshStageIntent::new(&debt, FreshStageSource::CanonicalOriginal, None);
            // The first recovery wrote the proof while it held S = intermediate.
            let _first_recovery = stage_twice.then(|| {
                RenumberedVolumeScope::enter(proven(RenumberedVolume::new(
                    &saved_root,
                    &saved_stage,
                )))
            });
            let proof = FreshStageProof::new(&intent, saved_stage.clone()).unwrap();
            drop(_first_recovery);
            write_private(
                &cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}.proof")),
                &proof.encode().unwrap(),
            );
            rotation_journal::record_fresh_store_identity(
                &resource_db,
                &cache_root,
                &saved_root_bytes,
                REPOSITORY,
                &payload,
                &saved_stage.encode().unwrap(),
            )
            .unwrap();
            Self {
                live_volume: live_volume(&cache_root),
                _directory: directory,
                resource_db,
                parent,
                cache_root,
                store,
                saved_root: saved_root_bytes,
                payload,
                intermediate_key,
            }
        }

        fn bind_debt(&self, uuid: [u8; 16]) {
            assert!(
                rotation_journal::bind_debt_volume(
                    &self.resource_db,
                    &self.cache_root,
                    REPOSITORY,
                    &self.payload,
                    &self.saved_root,
                    uuid,
                    rotation_journal::ROOT_VOLUME_OBSERVED,
                )
                .unwrap()
            );
        }

        fn bind_root(&self, uuid: [u8; 16]) {
            assert!(
                rotation_journal::bind_root_volume(
                    &self.resource_db,
                    &self.cache_root,
                    &self.saved_root,
                    &self.saved_root,
                    uuid,
                    rotation_journal::ROOT_VOLUME_OBSERVED,
                    1,
                )
                .unwrap()
            );
        }

        /// The parent marker, saved under the same old disk slot.
        fn write_marker(&self) {
            let marker = PreparationCacheRootMarker {
                schema: PREPARATION_ROOT_MARKER_SCHEMA.into(),
                version: PREPARATION_ROOT_MARKER_VERSION,
                root_path: self.parent.clone(),
                root_identity: renumber(&DirectoryIdentity::capture(&self.parent).unwrap()),
                coordinator_db_path: self.resource_db.clone(),
                nonce: NONCE.into(),
            };
            write_private(
                &self.parent.join(PREPARATION_ROOT_MARKER),
                &serde_json::to_vec(&marker).unwrap(),
            );
        }

        /// The UUID this volume reports, or one that names it nowhere.
        fn this_volume(&self) -> [u8; 16] {
            self.live_volume.unwrap_or(PLACEHOLDER_VOLUME)
        }

        fn recover(&self) -> Result<RecoveryProgress, RecoveryError> {
            recover_with_journal(&self.cache_root, &self.resource_db, REPOSITORY, deadline())
        }

        fn live_root(&self) -> Vec<u8> {
            DirectoryIdentity::capture(&self.cache_root)
                .unwrap()
                .encode()
                .unwrap()
        }

        /// Recovery finished every step and the journal moved on to the live
        /// root identity.
        fn assert_resumed(&self, result: Result<RecoveryProgress, RecoveryError>) {
            let progress = result.unwrap();
            assert!(progress.found_debt && progress.complete);
            assert!(self.store.is_dir());
            assert_eq!(std::fs::read_dir(&self.store).unwrap().count(), 0);
            assert!(
                !self
                    .cache_root
                    .join(format!("{REPOSITORY}.retired"))
                    .exists()
            );
            assert_eq!(std::fs::read_dir(&self.cache_root).unwrap().count(), 1);
            assert!(
                rotation_journal::load_record(
                    &self.resource_db,
                    &self.cache_root,
                    &self.live_root(),
                    REPOSITORY
                )
                .unwrap()
                .is_none()
            );
            let root = rotation_journal::root_volume_state(&self.resource_db, &self.cache_root)
                .unwrap()
                .unwrap();
            assert_eq!(root.saved_identity, self.live_root());
            assert_eq!(root.bound_volume, self.live_volume);
        }

        /// Recovery stopped naming `condition` and changed nothing.
        fn assert_refused(&self, result: Result<RecoveryProgress, RecoveryError>, condition: &str) {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(DEBT_REPROOF_REFUSED), "{error}");
            assert!(error.contains(condition), "{error}");
            assert_eq!(
                std::fs::read(self.store.join("package-index")).unwrap(),
                b"cached"
            );
            assert!(
                self.cache_root
                    .join(format!("{RECORD_PREFIX}{REPOSITORY}.json"))
                    .exists()
            );
            assert!(
                rotation_journal::load_record(
                    &self.resource_db,
                    &self.cache_root,
                    &self.saved_root,
                    REPOSITORY
                )
                .unwrap()
                .is_some()
            );
        }

        /// The condition this platform refuses on before anything recorded is
        /// consulted, if any.
        fn expected_refusal(&self, on_macos: &'static str) -> &'static str {
            if self.live_volume.is_some() {
                on_macos
            } else {
                LIVE_VOLUME_UNKNOWN
            }
        }
    }

    #[test]
    fn a_renumbered_debt_resumes_through_its_recorded_volume_uuid() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(fixture.this_volume());
        let result = fixture.recover();
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result);
        } else {
            // No stable volume identifier: the exact comparison stays.
            fixture.assert_refused(result, LIVE_VOLUME_UNKNOWN);
        }
    }

    #[test]
    fn a_renumbered_debt_whose_uuid_names_another_volume_is_refused() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(OTHER_VOLUME);
        fixture.bind_root(fixture.this_volume());
        fixture.write_marker();
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(DEBT_VOLUME_DIFFERS));
    }

    #[test]
    fn a_legacy_renumbered_debt_without_any_uuid_or_marker_is_refused() {
        let fixture = Renumbered::new(0);
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(NO_ROOT_MARKER));
    }

    #[test]
    fn a_legacy_renumbered_debt_resumes_through_its_root_binding() {
        let fixture = Renumbered::new(0);
        fixture.bind_root(fixture.this_volume());
        let result = fixture.recover();
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result);
            // Once no record of the debt remains, its binding is retired.
            assert!(
                rotation_journal::debt_volume_binding(
                    &fixture.resource_db,
                    &fixture.cache_root,
                    REPOSITORY,
                )
                .unwrap()
                .is_none()
            );
        } else {
            fixture.assert_refused(result, LIVE_VOLUME_UNKNOWN);
        }
    }

    #[test]
    fn a_legacy_renumbered_debt_resumes_through_its_root_marker() {
        let fixture = Renumbered::new(0);
        fixture.write_marker();
        let result = fixture.recover();
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result);
        } else {
            fixture.assert_refused(result, LIVE_VOLUME_UNKNOWN);
        }
    }

    #[test]
    fn a_renumbered_debt_whose_cache_root_inode_changed_is_refused() {
        let fixture = Renumbered::new(1);
        fixture.bind_debt(fixture.this_volume());
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(ROOT_INODE_DIFFERS));
    }

    /// Without the journal no proof runs at all: the renumbered in-cache
    /// witness is refused with its own reason on every platform.
    #[test]
    fn a_renumbered_witness_without_a_proof_is_refused_distinctly() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(fixture.this_volume());
        let error = recover(&fixture.cache_root, REPOSITORY, deadline())
            .unwrap_err()
            .to_string();
        assert!(error.contains(DEBT_REPROOF_REFUSED), "{error}");
        assert!(error.contains(UNPROVEN_RECORD), "{error}");
        assert_eq!(
            std::fs::read(fixture.store.join("package-index")).unwrap(),
            b"cached"
        );
    }

    /// A stage proof that outlived its completed journal row is cleared
    /// through the debt binding, which outlives the row for this reason.
    #[test]
    fn a_renumbered_stage_proof_left_after_completion_is_cleared_through_its_binding() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let cache_root = base.join("preparation-cache");
        std::fs::create_dir(&cache_root).unwrap();
        let store = cache_root.join(REPOSITORY);
        std::fs::create_dir(&store).unwrap();
        let resource_db = base.join("host-resources.db");
        let volume = live_volume(&cache_root);
        let uuid = volume.unwrap_or(PLACEHOLDER_VOLUME);

        let live_root = DirectoryIdentity::capture(&cache_root).unwrap();
        let saved_root = renumber(&live_root);
        let saved_fresh = renumber(&DirectoryIdentity::capture(&store).unwrap());
        let mut saved_original = saved_fresh.clone();
        saved_original.inode = saved_original.inode.wrapping_add(1_000_000);
        let debt =
            RotationDebt::new(REPOSITORY, TRANSACTION, saved_root.clone(), saved_original).unwrap();
        let payload = encode(&debt).unwrap();
        let saved_root_bytes = saved_root.encode().unwrap();
        let fresh_bytes = saved_fresh.encode().unwrap();
        let intent = FreshStageIntent::new(&debt, FreshStageSource::CanonicalOriginal, None);
        let proof_path = cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}.proof"));
        write_private(
            &proof_path,
            &FreshStageProof::new(&intent, saved_fresh)
                .unwrap()
                .encode()
                .unwrap(),
        );
        rotation_journal::publish(
            &resource_db,
            &cache_root,
            &saved_root_bytes,
            REPOSITORY,
            &payload,
        )
        .unwrap();
        rotation_journal::record_fresh_store_identity(
            &resource_db,
            &cache_root,
            &saved_root_bytes,
            REPOSITORY,
            &payload,
            &fresh_bytes,
        )
        .unwrap();
        assert!(
            rotation_journal::bind_debt_volume(
                &resource_db,
                &cache_root,
                REPOSITORY,
                &payload,
                &saved_root_bytes,
                uuid,
                rotation_journal::ROOT_VOLUME_OBSERVED,
            )
            .unwrap()
        );
        assert!(
            rotation_journal::bind_root_volume(
                &resource_db,
                &cache_root,
                &saved_root_bytes,
                &saved_root_bytes,
                uuid,
                rotation_journal::ROOT_VOLUME_OBSERVED,
                1,
            )
            .unwrap()
        );
        rotation_journal::complete_verified(
            &resource_db,
            &cache_root,
            &saved_root_bytes,
            REPOSITORY,
            &payload,
            &fresh_bytes,
        )
        .unwrap();

        let result = recover_with_journal(&cache_root, &resource_db, REPOSITORY, deadline());
        if volume.is_some() {
            let progress = result.unwrap();
            assert!(progress.complete);
            assert!(!proof_path.exists());
            assert!(store.is_dir());
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(ROOT_REPROOF_REFUSED), "{error}");
            assert!(proof_path.exists());
        }
    }

    // ---- Counting, filters, side paths ----------------------------------------

    fn counters_during(run: impl FnOnce()) -> BTreeMap<String, u64> {
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        run();
        drop(installed);
        recorder.totals().1
    }

    fn refusals(counters: &BTreeMap<String, u64>) -> Vec<&String> {
        counters
            .keys()
            .filter(|name| name.contains("refused"))
            .collect()
    }

    /// A refused recovery is counted once, under its condition, and leaves no
    /// proof active on the thread.
    #[test]
    fn a_refused_recovery_counts_once_under_its_condition_and_ends_its_scope() {
        let fixture = Renumbered::new(0);
        let expected = fixture.expected_refusal(NO_ROOT_MARKER);
        let mut result = None;
        let counters = counters_during(|| result = Some(fixture.recover()));
        fixture.assert_refused(result.unwrap(), expected);
        assert_eq!(
            counters.get("preparation_rotation_debt_volume_reproof_refused"),
            Some(&1)
        );
        assert_eq!(counters.get(debt_refusal_counter(expected)), Some(&1));
        assert!(!counters.contains_key("preparation_rotation_debt_volume_reproved"));
        assert!(no_proof_is_active());
    }

    /// A proven recovery stopped part-way ends its scope too.
    #[test]
    fn an_interrupted_proven_recovery_ends_its_scope() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(fixture.this_volume());
        let mut calls = 0;
        let result = recover_with_journal_and_root_guard(
            &fixture.cache_root,
            &fixture.resource_db,
            REPOSITORY,
            deadline(),
            || {
                calls += 1;
                if calls == 4 {
                    Err(io::Error::other("lease lost"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        assert!(no_proof_is_active());
        let (saved, live) = saved_and_live();
        assert!(!saved.same_directory(&live));
    }

    #[test]
    fn a_proof_reports_the_rule_that_first_proved_the_volume() {
        let fixture = Renumbered::new(0);
        fixture.bind_root(fixture.this_volume());
        let mut result = None;
        let counters = counters_during(|| result = Some(fixture.recover()));
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result.unwrap());
            assert_eq!(
                counters.get("preparation_rotation_debt_volume_reproved_root_volume_binding"),
                Some(&1)
            );
            assert!(
                !counters.contains_key("preparation_rotation_debt_volume_reproved_volume_uuid")
            );
        } else {
            fixture.assert_refused(result.unwrap(), LIVE_VOLUME_UNKNOWN);
        }
    }

    /// A binding left by an earlier debt of this repository (another payload)
    /// proves nothing about the debt journaled now.
    #[test]
    fn a_stale_binding_of_an_earlier_debt_does_not_prove_a_later_one() {
        let fixture = Renumbered::new(0);
        assert!(
            rotation_journal::insert_debt_volume_for_test(
                &fixture.resource_db,
                &fixture.cache_root,
                REPOSITORY,
                b"an earlier debt",
                &fixture.saved_root,
                fixture.this_volume(),
            )
            .unwrap()
        );
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(NO_ROOT_MARKER));
    }

    /// A binding for this payload that recorded another cache-root identity
    /// than the journal row saved does not prove the saved one.
    #[test]
    fn a_binding_of_another_root_identity_does_not_prove_the_saved_one() {
        let fixture = Renumbered::new(0);
        assert!(
            rotation_journal::insert_debt_volume_for_test(
                &fixture.resource_db,
                &fixture.cache_root,
                REPOSITORY,
                &fixture.payload,
                &fixture.live_root(),
                fixture.this_volume(),
            )
            .unwrap()
        );
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(NO_ROOT_MARKER));
    }

    /// Records written under a key an earlier re-proven recovery recorded for
    /// this volume are accepted after a second renumber.
    #[test]
    fn a_second_renumber_resumes_through_the_recorded_intermediate_key() {
        let fixture = Renumbered::with_stage_renumbered_twice();
        fixture.bind_debt(fixture.this_volume());
        assert!(
            rotation_journal::record_volume_key(
                &fixture.resource_db,
                &fixture.cache_root,
                &fixture.intermediate_key,
                fixture.this_volume(),
            )
            .unwrap()
        );
        let result = fixture.recover();
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result);
        } else {
            fixture.assert_refused(result, LIVE_VOLUME_UNKNOWN);
        }
    }

    #[test]
    fn a_second_renumber_without_the_intermediate_key_is_refused() {
        let fixture = Renumbered::with_stage_renumbered_twice();
        fixture.bind_debt(fixture.this_volume());
        let result = fixture.recover();
        fixture.assert_refused(result, fixture.expected_refusal(RECORD_KEY_UNPROVEN));
    }

    /// The live key is recorded under the live UUID whenever a proof is made,
    /// before anything is mutated.
    #[test]
    fn a_proven_recovery_records_its_live_key() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(fixture.this_volume());
        let result = fixture.recover();
        let live = DirectoryIdentity::capture(&fixture.cache_root).unwrap();
        let keys = rotation_journal::volume_keys(
            &fixture.resource_db,
            &fixture.cache_root,
            fixture.this_volume(),
        )
        .unwrap();
        if fixture.live_volume.is_some() {
            fixture.assert_resumed(result);
            assert_eq!(keys, vec![filesystem_key_text(&live)]);
        } else {
            fixture.assert_refused(result, LIVE_VOLUME_UNKNOWN);
            assert!(keys.is_empty());
        }
    }

    // ---- Records read outside a proof -----------------------------------------

    /// One renumbered debt with nothing written yet.
    fn renumbered_debt() -> (tempfile::TempDir, PathBuf, RotationDebt) {
        let directory = tempfile::tempdir().unwrap();
        let cache_root = directory.path().canonicalize().unwrap().join("cache");
        std::fs::create_dir(&cache_root).unwrap();
        let store = cache_root.join(REPOSITORY);
        std::fs::create_dir(&store).unwrap();
        let debt = RotationDebt::new(
            REPOSITORY,
            TRANSACTION,
            renumber(&DirectoryIdentity::capture(&cache_root).unwrap()),
            renumber(&DirectoryIdentity::capture(&store).unwrap()),
        )
        .unwrap();
        (directory, cache_root, debt)
    }

    fn assert_unproven(result: io::Result<impl std::fmt::Debug>) {
        let error = result.unwrap_err();
        assert_eq!(debt_volume_refusal_condition(&error), Some(UNPROVEN_RECORD));
        assert!(error.to_string().contains(DEBT_REPROOF_REFUSED), "{error}");
    }

    /// Each record kind that names the cache root is refused with the
    /// distinct reason when no proof covers its saved device, and reading it
    /// counts nothing (only the recovery entry point counts).
    #[test]
    fn every_record_kind_refuses_an_unproven_renumber_without_counting() {
        let counters = counters_during(|| {
            let (_directory, cache_root, debt) = renumbered_debt();
            assert_unproven(RotationDebt::from_journal_payload(
                &cache_root,
                REPOSITORY,
                &encode(&debt).unwrap(),
            ));

            let (_directory, cache_root, debt) = renumbered_debt();
            let intent = FreshStageIntent::new(&debt, FreshStageSource::CanonicalOriginal, None);
            write_private(
                &cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}.intent")),
                &encode_fresh_stage_intent(&intent).unwrap(),
            );
            assert_unproven(stage_transaction_debt(&cache_root, REPOSITORY));

            let (_directory, cache_root, debt) = renumbered_debt();
            let stage = cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}"));
            std::fs::create_dir(&stage).unwrap();
            let intent = FreshStageIntent::new(&debt, FreshStageSource::CanonicalOriginal, None);
            let proof = FreshStageProof::new(
                &intent,
                renumber(&DirectoryIdentity::capture(&stage).unwrap()),
            )
            .unwrap();
            write_private(
                &cache_root.join(format!("{FRESH_STAGE_PREFIX}{REPOSITORY}.proof")),
                &proof.encode().unwrap(),
            );
            assert_unproven(stage_transaction_debt(&cache_root, REPOSITORY));

            let (_directory, cache_root, debt) = renumbered_debt();
            write_private(
                &cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}{SCRATCH_SUFFIX}")),
                &encode(&debt).unwrap(),
            );
            assert_unproven(read_or_promote_scratch_with_root_guard(
                &cache_root,
                REPOSITORY,
                &mut || Ok(()),
            ));

            let (_directory, cache_root, debt) = renumbered_debt();
            write_private(
                &cache_root.join(format!("{RECORD_PREFIX}{REPOSITORY}.json")),
                &encode(&debt).unwrap(),
            );
            assert_unproven(read(&cache_root, REPOSITORY));
            // The diagnostic read still names the record.
            assert_eq!(
                recorded_retired_component(&cache_root, REPOSITORY).unwrap(),
                Some(format!("{REPOSITORY}.retired"))
            );
        });
        assert!(refusals(&counters).is_empty(), "{counters:?}");
    }

    /// The unproven reason carries the condition a non-required proof failed
    /// on, when one was attempted.
    #[test]
    fn an_unproven_record_reports_the_condition_its_proof_failed_on() {
        let (_directory, cache_root, debt) = renumbered_debt();
        let _scope = RenumberedVolumeScope::enter(VolumeProof {
            renumbered: None,
            unproven: Some(DEBT_VOLUME_DIFFERS),
        });
        let error =
            RotationDebt::from_journal_payload(&cache_root, REPOSITORY, &encode(&debt).unwrap())
                .unwrap_err();
        assert_eq!(
            debt_volume_refusal_condition(&error),
            Some(DEBT_VOLUME_DIFFERS)
        );
    }

    // ---- Exact debts ----------------------------------------------------------

    /// A journaled debt saved under the live identity, after the root re-proof
    /// ran (it binds the root's UUID when one is known).
    fn exact_debt(bind_root: bool) -> (tempfile::TempDir, PathBuf, PathBuf, Vec<u8>) {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let cache_root = base.join("cache");
        std::fs::create_dir(&cache_root).unwrap();
        let store = cache_root.join(REPOSITORY);
        std::fs::create_dir(&store).unwrap();
        let resource_db = base.join("host-resources.db");
        let root = DirectoryIdentity::capture(&cache_root).unwrap();
        let debt = RotationDebt::new(
            REPOSITORY,
            TRANSACTION,
            root.clone(),
            DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        let payload = encode(&debt).unwrap();
        let root_bytes = root.encode().unwrap();
        rotation_journal::publish(&resource_db, &cache_root, &root_bytes, REPOSITORY, &payload)
            .unwrap();
        if bind_root {
            reconcile_journal_root_volume(&cache_root, &resource_db, &root, &root_bytes).unwrap();
        }
        (directory, cache_root, resource_db, payload)
    }

    fn prove_exact(
        cache_root: &Path,
        resource_db: &Path,
        payload: &[u8],
    ) -> io::Result<VolumeProof> {
        let live = DirectoryIdentity::capture(cache_root).unwrap();
        prove_renumbered_debt_volume(
            cache_root,
            resource_db,
            REPOSITORY,
            &live,
            &live.encode().unwrap(),
            None,
            Some(payload),
        )
    }

    #[test]
    fn an_exact_legacy_debt_gains_an_observed_binding_where_a_uuid_is_known() {
        let (_directory, cache_root, resource_db, payload) = exact_debt(true);
        assert_eq!(
            prove_exact(&cache_root, &resource_db, &payload).unwrap(),
            VolumeProof::default()
        );
        let binding =
            rotation_journal::debt_volume_binding(&resource_db, &cache_root, REPOSITORY).unwrap();
        assert_eq!(binding.is_some(), live_volume(&cache_root).is_some());
        if let Some(binding) = binding {
            assert_eq!(binding.rule, rotation_journal::ROOT_VOLUME_OBSERVED);
            assert!(binding.names_payload(&payload));
        }
    }

    /// Without a root binding for the same UUID nothing shows the slot still
    /// holds this volume, so no UUID is recorded for the debt.
    #[test]
    fn an_exact_debt_is_not_bound_while_its_root_has_no_matching_binding() {
        let (_directory, cache_root, resource_db, payload) = exact_debt(false);
        prove_exact(&cache_root, &resource_db, &payload).unwrap();
        assert!(
            rotation_journal::debt_volume_binding(&resource_db, &cache_root, REPOSITORY)
                .unwrap()
                .is_none()
        );
    }

    /// A different disk in the same slot can show the same device number and
    /// inode: an exact debt whose recorded UUID differs is refused.
    #[test]
    fn an_exact_debt_whose_recorded_uuid_names_another_volume_is_refused() {
        let (_directory, cache_root, resource_db, payload) = exact_debt(false);
        let root = DirectoryIdentity::capture(&cache_root).unwrap();
        assert!(
            rotation_journal::insert_debt_volume_for_test(
                &resource_db,
                &cache_root,
                REPOSITORY,
                &payload,
                &root.encode().unwrap(),
                OTHER_VOLUME,
            )
            .unwrap()
        );
        let result = prove_exact(&cache_root, &resource_db, &payload);
        if live_volume(&cache_root).is_some() {
            assert_eq!(
                debt_volume_refusal_condition(&result.unwrap_err()),
                Some(DEBT_VOLUME_DIFFERS)
            );
        } else {
            assert_eq!(result.unwrap(), VolumeProof::default());
        }
    }

    // ---- No proof without a record that needs one ------------------------------

    /// A binding kept after its journal row completed proves something only
    /// while an in-cache record still names its saved identity; otherwise no
    /// proof is made and nothing is counted.
    #[test]
    fn a_kept_binding_without_a_record_that_needs_it_proves_nothing() {
        let fixture = Renumbered::new(0);
        fixture.bind_debt(fixture.this_volume());
        for name in [
            format!("{RECORD_PREFIX}{REPOSITORY}.json"),
            format!("{FRESH_STAGE_PREFIX}{REPOSITORY}.proof"),
        ] {
            std::fs::remove_file(fixture.cache_root.join(name)).unwrap();
        }
        let live = DirectoryIdentity::capture(&fixture.cache_root).unwrap();
        let mut proof = None;
        let counters = counters_during(|| {
            proof = Some(
                prove_renumbered_debt_volume(
                    &fixture.cache_root,
                    &fixture.resource_db,
                    REPOSITORY,
                    &live,
                    &live.encode().unwrap(),
                    None,
                    None,
                )
                .unwrap(),
            );
        });
        assert_eq!(proof.unwrap(), VolumeProof::default());
        assert!(!counters.contains_key("preparation_rotation_debt_volume_reproved"));
    }
}

/// Test support: the identity `live` had under another disk slot.
#[cfg(test)]
fn renumbered_for_test(live: &DirectoryIdentity) -> DirectoryIdentity {
    let filesystem_id = if live.filesystem_id == "00000000ffffffff" {
        "11111111eeeeeeee"
    } else {
        "00000000ffffffff"
    };
    DirectoryIdentity {
        device: live.device.wrapping_add(4),
        inode: live.inode,
        filesystem_id: filesystem_id.into(),
    }
}

/// Test support: journal a debt for `repository` whose every identity was
/// saved under another disk slot, with no in-cache record yet (a crash right
/// after journaling, then a remount). With `bind_live_volume`, the debt's
/// volume UUID is recorded as the live one where the platform reports one.
/// Returns whether the live volume UUID is known.
#[cfg(test)]
pub(crate) fn publish_renumbered_journal_debt_for_test(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    bind_live_volume: bool,
) -> bool {
    let store = cache_root.join(repository);
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("old-cache"), b"interrupted before a remount").unwrap();
    let live_root = DirectoryIdentity::capture(cache_root).unwrap();
    let saved_root = renumbered_for_test(&live_root);
    let debt = RotationDebt::new(
        repository,
        &new_transaction_id(),
        saved_root.clone(),
        renumbered_for_test(&DirectoryIdentity::capture(&store).unwrap()),
    )
    .unwrap();
    let payload = encode(&debt).unwrap();
    let saved_bytes = saved_root.encode().unwrap();
    super::rotation_journal::publish(resource_db, cache_root, &saved_bytes, repository, &payload)
        .unwrap();
    let live_volume =
        crate::volume_identity::volume_identity(cache_root, live_root.device, live_root.inode)
            .uuid();
    if let (true, Some(uuid)) = (bind_live_volume, live_volume) {
        assert!(
            super::rotation_journal::bind_debt_volume(
                resource_db,
                cache_root,
                repository,
                &payload,
                &saved_bytes,
                uuid,
                super::rotation_journal::ROOT_VOLUME_OBSERVED,
            )
            .unwrap()
        );
    }
    live_volume.is_some()
}

/// Test support: the volume UUID the cache root reports, if any.
#[cfg(test)]
pub(crate) fn volume_uuid_for_test(cache_root: &Path) -> Option<[u8; 16]> {
    let identity = DirectoryIdentity::capture(cache_root).ok()?;
    crate::volume_identity::volume_identity(cache_root, identity.device, identity.inode).uuid()
}

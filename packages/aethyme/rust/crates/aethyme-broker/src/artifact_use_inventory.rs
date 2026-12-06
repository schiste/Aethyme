//! Whole-inventory reconciliation of `.aethyme/run/artifact-use/`.
//!
//! Per checkout key (a hash of the checkout path) the directory holds
//! `<key>.lock`, `<key>.init.lock` and `<key>.markers/`. Nothing removed a
//! key's layout when its checkout was retired, and the strict per-session
//! reconcile only handles a still-existing, closed, registry-witnessed
//! checkout. On one busy repository 11,691 keys (35k files) were left, 11,367
//! of them with an empty marker directory, and 601 markers, 464 of them on
//! checkouts that no longer exist.
//!
//! This reconciler walks the whole directory once. For each key it takes the
//! init lock and the checkout lock exclusively, both without waiting: a key
//! either is held (a producer is alive or one is initializing; skipped) or
//! nobody can start work on it until the locks drop. Under the locks it
//! classifies the checkout the markers name as Gone (the path does not
//! exist), Replaced (it exists but is not the object the marker recorded) or
//! Live, and applies the rules in [`decide`]. Every removal is re-decided from
//! a fresh read of the marker immediately before its unlink, under the locks.
//!
//! # Why removing a layout under the locks is safe
//!
//! Producers lock in this order ([`ArtifactUseLocations::initialize_layout`]):
//! the init lock exclusively while creating the marker directory and the
//! checkout lock file, then the init lock is released, then they open the
//! checkout lock file again, take it shared (never waiting) and re-verify
//! that the path still names the locked inode. Holding both locks exclusively
//! means no producer is past the shared acquisition and none is inside
//! initialization. The remaining windows end in a refusal, never in an
//! unprotected producer:
//!
//! * a producer waiting on the init lock we remove acquires the old inode
//!   after we drop it, and `verify_named_lock_file` fails: admission is
//!   refused and the next attempt initializes a fresh layout;
//! * a producer that opened the checkout lock file before our unlink and
//!   takes it shared afterwards fails the same verification;
//! * a producer between releasing the init lock and opening the lock file
//!   again would create a fresh lock file with no marker directory and fail
//!   at the marker write. That needs `ArtifactUseLocations::resolve` to have
//!   found the checkout, so for a Gone checkout the path is checked absent
//!   again under both locks right before the first unlink, and for a key
//!   whose checkout cannot be named at all (orphaned layout) the marker
//!   directory and lock must also be quiet for the whole quiet window.
//!
//! Unlink order is marker directory, checkout lock, init lock: the init lock
//! stays held until last, so no producer can start initializing a replacement
//! layout in the middle of the removal.

use std::collections::BTreeMap;

use super::*;

/// Hex digits of a checkout key (SHA-256).
const KEY_HEX_LEN: usize = 64;
/// Directory entries one pass reads from the runtime directory, at most.
const MAX_RUNTIME_ENTRIES: usize = 400_000;
/// Per-marker verdicts one report carries, at most.
const MAX_REPORTED_VERDICTS: usize = 500;

/// Whether anything is using a checkout, from one open-file snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CheckoutUse {
    Clear,
    InUse,
    Unknown,
}

/// What the reconciler needs to know that is not on disk in the runtime
/// directory: the broker's records and the host's process-use snapshot.
pub(crate) trait InventoryWorld {
    /// Whether any process uses `checkout`. Expensive: the first call of a run
    /// takes the host snapshot, later calls reuse it.
    fn checkout_use(&self, checkout: &Path) -> CheckoutUse;
    /// Whether every session recorded at `checkout` is cleaned or closed, or
    /// has been idle for the quiet window. A checkout no session records is
    /// not quiet: nobody is known to own it.
    fn owner_quiet(&self, checkout: &Path) -> bool;
    /// The checkout path some session records for `key`, whatever its state.
    fn session_path_for_key(&self, key: &str) -> Option<PathBuf>;
    /// Whether an open (not closed, not cleaned) session records `key`.
    fn open_session_holds_key(&self, key: &str) -> bool;
}

/// What bounds one pass and whether it changes anything.
pub(crate) struct InventoryLimits {
    /// A `pre_dispatch` marker on a live checkout must be this old, and an
    /// orphaned layout this quiet, before it is removed.
    pub(crate) quiet: Duration,
    /// Files one applied pass removes at most (markers and layout files).
    pub(crate) removal_cap: usize,
    pub(crate) deadline: Option<Instant>,
    /// Remove (`true`) or only report what would be removed. A plan ignores
    /// the cap and the pacer.
    pub(crate) apply: bool,
}

/// The unlink gate of one pass: `before` asks permission (false stops the
/// pass), `after` reports one removal.
pub(crate) struct InventoryPacing<'a> {
    pub(crate) before: &'a mut dyn FnMut(Option<Instant>) -> bool,
    pub(crate) after: &'a mut dyn FnMut(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckoutClass {
    Gone,
    Replaced,
    Live,
    /// The path could not be examined.
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VerdictAction {
    /// Removed in an applied pass; would be removed in a plan.
    Remove,
    KeptProducerAlive,
    KeptUnproven,
}

/// What one marker's verdict was.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct MarkerVerdict {
    /// The first 12 hex digits of the checkout key.
    pub(crate) key: String,
    pub(crate) nonce: String,
    pub(crate) phase: &'static str,
    pub(crate) checkout: CheckoutClass,
    pub(crate) action: VerdictAction,
    pub(crate) reason: &'static str,
}

/// What one pass did (or, planned, would do). The counters are the
/// `artifact_use_reconcile_*` metrics.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct InventoryReport {
    pub(crate) applied: bool,
    /// Keys examined.
    pub(crate) examined: u64,
    /// Keys skipped because an init or checkout lock was held.
    pub(crate) kept_live: u64,
    /// Markers kept because their producer is proven present.
    pub(crate) kept_producer_alive: u64,
    /// Markers (or keys) kept without proof either way.
    pub(crate) kept_unproven: u64,
    pub(crate) markers_removed: u64,
    pub(crate) layout_removed: u64,
    /// An I/O error, or a removal that did not complete.
    pub(crate) failed: u64,
    /// Files removed (or, planned, that would be): markers and layout files.
    pub(crate) files_removed: u64,
    /// The cap, the deadline or the pacer ended the pass before the
    /// listing did; the next run continues.
    pub(crate) capped: bool,
    pub(crate) paced_stop: bool,
    /// Runtime-directory entries that are not part of any key's layout.
    pub(crate) foreign_entries: u64,
    pub(crate) markers: Vec<MarkerVerdict>,
    pub(crate) markers_truncated: bool,
}

impl InventoryReport {
    fn verdict(&mut self, verdict: MarkerVerdict) {
        if self.markers.len() < MAX_REPORTED_VERDICTS {
            self.markers.push(verdict);
        } else {
            self.markers_truncated = true;
        }
    }
}

#[derive(Default)]
struct KeyParts {
    lock: bool,
    init: bool,
    markers: bool,
}

/// The verdict of [`decide`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decision {
    Remove(&'static str),
    KeepProducerAlive(&'static str),
    KeepUnproven(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Presence {
    /// Same PID and start token, or the recorded process group is present (or
    /// not confirmed absent).
    Present,
    Absent,
}

/// Reconcile the whole artifact-use inventory of the repository at
/// `primary_root`. See the module documentation for the rules.
pub(crate) fn reconcile_inventory(
    primary_root: &Path,
    world: &dyn InventoryWorld,
    limits: &InventoryLimits,
    pacing: &mut InventoryPacing<'_>,
) -> io::Result<InventoryReport> {
    let _span = crate::phase_telemetry::span("artifact_use_reconcile");
    let mut report = InventoryReport {
        applied: limits.apply,
        ..InventoryReport::default()
    };
    if !cfg!(unix) {
        return Ok(report);
    }
    let Some(runtime_dir) = existing_runtime_directory(primary_root)? else {
        return Ok(report);
    };
    let keys = list_keys(&runtime_dir, &mut report)?;
    let mut run = Run {
        runtime_dir: &runtime_dir,
        world,
        limits,
        pacing,
        report,
        stop: false,
    };
    for (key, parts) in &keys {
        if run.stop {
            break;
        }
        if limits
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            run.report.capped = true;
            break;
        }
        run.report.examined += 1;
        run.key(key, parts);
    }
    let report = run.report;
    for (name, count) in [
        ("artifact_use_reconcile_examined", report.examined),
        ("artifact_use_reconcile_kept_live", report.kept_live),
        (
            "artifact_use_reconcile_kept_producer_alive",
            report.kept_producer_alive,
        ),
        ("artifact_use_reconcile_kept_unproven", report.kept_unproven),
        (
            "artifact_use_reconcile_markers_removed",
            report.markers_removed,
        ),
        (
            "artifact_use_reconcile_layout_removed",
            report.layout_removed,
        ),
        ("artifact_use_reconcile_failed", report.failed),
    ] {
        // Counters are one event each; a pass bounds how many it emits.
        for _ in 0..count.min(20_000) {
            crate::phase_telemetry::add(name, Duration::ZERO);
        }
    }
    Ok(report)
}

/// The runtime directory when it exists as a real directory directly under
/// the repository's `.aethyme/run`; `None` when there is none yet.
fn existing_runtime_directory(primary_root: &Path) -> io::Result<Option<PathBuf>> {
    let primary_root = primary_root.canonicalize()?;
    let runtime_dir = primary_root
        .join(".aethyme")
        .join("run")
        .join("artifact-use");
    match fs::symlink_metadata(&runtime_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(invalid_marker(
                "artifact-use runtime path is not a real directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    if runtime_dir.canonicalize()? != runtime_dir {
        return Err(invalid_marker(
            "artifact-use runtime directory path changed or contains a symlink",
        ));
    }
    Ok(Some(runtime_dir))
}

fn list_keys(
    runtime_dir: &Path,
    report: &mut InventoryReport,
) -> io::Result<BTreeMap<String, KeyParts>> {
    let _span = crate::phase_telemetry::span("artifact_use_reconcile_list");
    let mut keys: BTreeMap<String, KeyParts> = BTreeMap::new();
    for (count, entry) in fs::read_dir(runtime_dir)?.enumerate() {
        if count >= MAX_RUNTIME_ENTRIES {
            report.capped = true;
            break;
        }
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            report.foreign_entries += 1;
            continue;
        };
        let (key, part) = if let Some(key) = name.strip_suffix(".init.lock") {
            (key, 1)
        } else if let Some(key) = name.strip_suffix(".lock") {
            (key, 0)
        } else if let Some(key) = name.strip_suffix(".markers") {
            (key, 2)
        } else {
            report.foreign_entries += 1;
            continue;
        };
        if key.len() != KEY_HEX_LEN || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            report.foreign_entries += 1;
            continue;
        }
        let parts = keys.entry(key.to_owned()).or_default();
        match part {
            0 => parts.lock = true,
            1 => parts.init = true,
            _ => parts.markers = true,
        }
    }
    Ok(keys)
}

struct Run<'a, 'p> {
    runtime_dir: &'a Path,
    world: &'a dyn InventoryWorld,
    limits: &'a InventoryLimits,
    pacing: &'a mut InventoryPacing<'p>,
    report: InventoryReport,
    stop: bool,
}

/// One marker read from a key's marker directory.
struct MarkerRead {
    path: PathBuf,
    marker: ArtifactUseMarker,
}

/// A key's marker directory as read under the locks.
enum MarkerInventory {
    Missing,
    Read(Vec<MarkerRead>, usize),
    /// Something in the directory is unreadable or unexpected: nothing in it
    /// is removed and the layout stays.
    Blocked,
}

enum Resolved {
    Path(PathBuf),
    /// No marker and no session names the checkout: an orphaned layout.
    Orphan,
}

impl Run<'_, '_> {
    /// May one more file be removed? Plans always may; an applied pass
    /// respects the cap, the deadline and the pacer.
    fn may_remove(&mut self) -> bool {
        if !self.limits.apply {
            return true;
        }
        if self.report.files_removed >= self.limits.removal_cap as u64 {
            self.report.capped = true;
            self.stop = true;
            return false;
        }
        if !(self.pacing.before)(self.limits.deadline) {
            self.report.paced_stop = true;
            self.report.capped = true;
            self.stop = true;
            return false;
        }
        true
    }

    fn removed_one_file(&mut self) {
        self.report.files_removed += 1;
        if self.limits.apply {
            (self.pacing.after)(0);
        }
    }

    fn key(&mut self, key: &str, parts: &KeyParts) {
        let init_path = self.runtime_dir.join(format!("{key}.init.lock"));
        let lock_path = self.runtime_dir.join(format!("{key}.lock"));
        let marker_dir = self.runtime_dir.join(format!("{key}.markers"));

        // Both locks, exclusively, without waiting. A held lock is a live
        // producer or an initializer: the key is in use, not a failure.
        let init = match self.try_lock(&init_path, parts.init) {
            LockTry::Held => return,
            LockTry::Failed => return,
            LockTry::Absent => None,
            LockTry::Got(lock) => Some(lock),
        };
        let lock = match self.try_lock(&lock_path, parts.lock) {
            LockTry::Held | LockTry::Failed => return,
            LockTry::Absent => None,
            LockTry::Got(lock) => Some(lock),
        };

        let inventory = match read_markers(&marker_dir, key) {
            Ok(inventory) => inventory,
            Err(_) => {
                self.report.failed += 1;
                return;
            }
        };
        let (reads, unreadable) = match &inventory {
            MarkerInventory::Missing => (&[][..], 0),
            MarkerInventory::Read(reads, unreadable) => (reads.as_slice(), *unreadable),
            MarkerInventory::Blocked => {
                self.report.kept_unproven += 1;
                return;
            }
        };
        self.report.kept_unproven += unreadable as u64;

        let resolved = match reads.first() {
            Some(first) => Resolved::Path(PathBuf::from(&first.marker.checkout_root)),
            None => match self.world.session_path_for_key(key) {
                Some(path) => Resolved::Path(path),
                None => Resolved::Orphan,
            },
        };

        let presence = match &resolved {
            Resolved::Path(path) => Some(checkout_presence(path)),
            Resolved::Orphan => None,
        };

        let mut remaining = unreadable;
        for read in reads {
            if self.stop {
                remaining += 1;
                continue;
            }
            let class = match (&resolved, &presence) {
                (Resolved::Path(path), Some(presence)) => {
                    marker_class(&read.marker, path, presence)
                }
                _ => CheckoutClass::Unknown,
            };
            if !self.marker(key, read, class, &resolved, &marker_dir) {
                remaining += 1;
            }
        }

        // The layout goes only when nothing is left in the marker directory
        // and the checkout is gone (or never named).
        if remaining > 0 || self.stop {
            return;
        }
        let Some(init) = init else {
            // Without the init lock a producer could be creating the layout.
            return;
        };
        let layout_removable = match &resolved {
            Resolved::Path(path) => {
                // Absent again now, under both locks.
                !self.world.open_session_holds_key(key) && path_is_absent(path)
            }
            Resolved::Orphan => {
                !self.world.open_session_holds_key(key)
                    && layout_quiet(&marker_dir, &lock_path, self.limits.quiet)
            }
        };
        if layout_removable {
            self.remove_layout(&marker_dir, &lock_path, &init_path, lock, init);
        }
    }

    /// Decide one marker from a fresh read and remove it when the verdict is
    /// to. Returns whether the marker is gone (or would be, planned).
    fn marker(
        &mut self,
        key: &str,
        first_read: &MarkerRead,
        class: CheckoutClass,
        resolved: &Resolved,
        marker_dir: &Path,
    ) -> bool {
        // Re-read under the locks: the decision uses what the file says now.
        let fresh = match read_marker_file(&first_read.path) {
            Ok(marker) if marker == first_read.marker => marker,
            _ => {
                self.report.failed += 1;
                return false;
            }
        };
        let checkout = match resolved {
            Resolved::Path(path) => Some(path.as_path()),
            Resolved::Orphan => None,
        };
        let decision = decide(
            &fresh,
            class,
            &first_read.path,
            checkout,
            self.world,
            self.limits,
        );
        let phase = match fresh.phase {
            ArtifactUsePhase::PreDispatch => "pre_dispatch",
            ArtifactUsePhase::Running => "running",
        };
        let (action, reason) = match decision {
            Decision::Remove(reason) => (VerdictAction::Remove, reason),
            Decision::KeepProducerAlive(reason) => (VerdictAction::KeptProducerAlive, reason),
            Decision::KeepUnproven(reason) => (VerdictAction::KeptUnproven, reason),
        };
        match decision {
            Decision::KeepProducerAlive(_) => self.report.kept_producer_alive += 1,
            Decision::KeepUnproven(_) => self.report.kept_unproven += 1,
            Decision::Remove(_) => {}
        }
        self.report.verdict(MarkerVerdict {
            key: key.chars().take(12).collect(),
            nonce: fresh.nonce.clone(),
            phase,
            checkout: class,
            action,
            reason,
        });
        if !matches!(decision, Decision::Remove(_)) {
            return false;
        }
        if !self.may_remove() {
            return false;
        }
        if self.limits.apply {
            // Immediately before the unlink: still the same bytes.
            match read_marker_file(&first_read.path) {
                Ok(again) if again == fresh => {}
                _ => {
                    self.report.failed += 1;
                    return false;
                }
            }
            if fs::remove_file(&first_read.path).is_err() {
                self.report.failed += 1;
                return false;
            }
            let _ = sync_directory(marker_dir);
        }
        self.report.markers_removed += 1;
        self.removed_one_file();
        true
    }

    fn try_lock(&mut self, path: &Path, expected: bool) -> LockTry {
        if !expected {
            return LockTry::Absent;
        }
        let file = match open_existing_lock_readwrite(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return LockTry::Absent,
            Err(_) => {
                self.report.failed += 1;
                return LockTry::Failed;
            }
        };
        match super::super::ExclusiveFileLock::try_acquire(file) {
            Ok(Some(lock)) => {
                if super::super::verify_named_lock_file(path, &lock.file).is_err() {
                    self.report.failed += 1;
                    return LockTry::Failed;
                }
                LockTry::Got(lock)
            }
            Ok(None) => {
                self.report.kept_live += 1;
                LockTry::Held
            }
            Err(_) => {
                self.report.failed += 1;
                LockTry::Failed
            }
        }
    }

    /// Remove marker directory, checkout lock and init lock, in that order,
    /// while holding both locks (see the module documentation).
    fn remove_layout(
        &mut self,
        marker_dir: &Path,
        lock_path: &Path,
        init_path: &Path,
        lock: Option<super::super::ExclusiveFileLock>,
        init: super::super::ExclusiveFileLock,
    ) {
        let marker_dir_exists = path_exists(marker_dir).unwrap_or(true);
        let files = usize::from(marker_dir_exists) + usize::from(lock.is_some()) + 1;
        // A layout is removed whole or not at all: it needs room for all of
        // its files under the cap.
        if self.limits.apply
            && self.report.files_removed + files as u64 > self.limits.removal_cap as u64
        {
            self.report.capped = true;
            self.stop = true;
            return;
        }
        for _ in 0..files {
            if !self.may_remove() {
                return;
            }
        }
        if self.limits.apply {
            if marker_dir_exists {
                // Fails when anything appeared since the inventory: kept.
                if fs::remove_dir(marker_dir).is_err() {
                    self.report.failed += 1;
                    return;
                }
            }
            if let Some(lock) = &lock
                && (super::super::verify_named_lock_file(lock_path, &lock.file).is_err()
                    || fs::remove_file(lock_path).is_err())
            {
                self.report.failed += 1;
                return;
            }
            if super::super::verify_named_lock_file(init_path, &init.file).is_err()
                || fs::remove_file(init_path).is_err()
            {
                self.report.failed += 1;
                return;
            }
            let _ = sync_directory(self.runtime_dir);
        }
        self.report.layout_removed += 1;
        for _ in 0..files {
            self.removed_one_file();
        }
    }
}

enum LockTry {
    Got(super::super::ExclusiveFileLock),
    Held,
    Failed,
    Absent,
}

/// Read a key's markers. `Blocked` for any entry that is not a readable
/// marker file named for its own nonce; unreadable markers are counted.
fn read_markers(marker_dir: &Path, key: &str) -> io::Result<MarkerInventory> {
    let metadata = match fs::symlink_metadata(marker_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(MarkerInventory::Missing);
        }
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_dir() {
        return Ok(MarkerInventory::Blocked);
    }
    let mut reads = Vec::new();
    let mut unreadable = 0_usize;
    for (count, entry) in fs::read_dir(marker_dir)?.enumerate() {
        if count >= MAX_MARKERS_PER_CHECKOUT {
            return Ok(MarkerInventory::Blocked);
        }
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Ok(MarkerInventory::Blocked);
        };
        let Some(nonce) = name.strip_suffix(".json") else {
            return Ok(MarkerInventory::Blocked);
        };
        let path = entry.path();
        match read_marker_file(&path) {
            Ok(marker)
                if marker.nonce == nonce
                    && marker.checkout_key == key
                    && checkout_key(Path::new(&marker.checkout_root))? == key =>
            {
                reads.push(MarkerRead { path, marker });
            }
            _ => unreadable += 1,
        }
    }
    reads.sort_by(|left, right| left.path.cmp(&right.path));
    if unreadable > 0 && reads.is_empty() {
        return Ok(MarkerInventory::Blocked);
    }
    Ok(MarkerInventory::Read(reads, unreadable))
}

enum CheckoutPresence {
    Gone,
    Exists(DirectoryIdentity),
    Unknown,
}

fn checkout_presence(path: &Path) -> CheckoutPresence {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => CheckoutPresence::Gone,
        Err(_) => CheckoutPresence::Unknown,
        Ok(_) => match directory_identity(path) {
            Ok(identity) => CheckoutPresence::Exists(identity),
            Err(_) => CheckoutPresence::Unknown,
        },
    }
}

fn path_is_absent(path: &Path) -> bool {
    matches!(checkout_presence(path), CheckoutPresence::Gone)
}

/// The class of the checkout object `marker` recorded, given what is at
/// `path` now. Only a differing inode, or differing stable volume UUIDs,
/// prove another object; a schema-1 marker's device numbers change on remount
/// and prove nothing.
fn marker_class(
    marker: &ArtifactUseMarker,
    path: &Path,
    presence: &CheckoutPresence,
) -> CheckoutClass {
    match presence {
        CheckoutPresence::Gone => CheckoutClass::Gone,
        CheckoutPresence::Unknown => CheckoutClass::Unknown,
        CheckoutPresence::Exists(identity) => {
            if marker.checkout_inode != identity.inode {
                return CheckoutClass::Replaced;
            }
            if marker.schema_version == STABLE_MARKER_SCHEMA_VERSION
                && let (Some(recorded), Some(current)) = (
                    marker.checkout_volume_uuid,
                    capture_stable_volume_uuid(path, identity),
                )
                && recorded != current
            {
                return CheckoutClass::Replaced;
            }
            CheckoutClass::Live
        }
    }
}

/// The rules. Called with a fresh read of the marker, under both locks.
fn decide(
    marker: &ArtifactUseMarker,
    class: CheckoutClass,
    marker_path: &Path,
    checkout: Option<&Path>,
    world: &dyn InventoryWorld,
    limits: &InventoryLimits,
) -> Decision {
    match class {
        CheckoutClass::Unknown => Decision::KeepUnproven("checkout_unexamined"),
        // The checkout object the marker protects no longer exists: no
        // producer holds the lock, so only a producer proven still present
        // keeps the marker (its process may yet exit and report).
        CheckoutClass::Gone | CheckoutClass::Replaced => {
            let reason = if class == CheckoutClass::Gone {
                "checkout_gone"
            } else {
                "checkout_replaced"
            };
            match marker.process.as_ref().map(producer_presence) {
                Some(Presence::Present) => Decision::KeepProducerAlive("producer_present"),
                Some(Presence::Absent) | None => Decision::Remove(reason),
            }
        }
        CheckoutClass::Live => match (&marker.phase, marker.process.as_ref()) {
            (ArtifactUsePhase::Running, Some(process)) => {
                if producer_proved_exited(marker) {
                    Decision::Remove("producer_exited")
                } else if producer_presence(process) == Presence::Present {
                    Decision::KeepProducerAlive("producer_present")
                } else {
                    Decision::KeepUnproven("producer_not_proved_exited")
                }
            }
            (ArtifactUsePhase::Running, None) => Decision::KeepUnproven("running_without_identity"),
            (ArtifactUsePhase::PreDispatch, Some(_)) => {
                Decision::KeepUnproven("pre_dispatch_with_process")
            }
            (ArtifactUsePhase::PreDispatch, None) => {
                // The lock proves no producer is alive; the marker proves
                // nothing (a child may have run: the broker killed between
                // spawn and persist, or a failed identity capture). The
                // quiet window makes a live orphan unlikely and the
                // process-use snapshot checks for one.
                let Some(checkout) = checkout else {
                    return Decision::KeepUnproven("checkout_unexamined");
                };
                if !file_older_than(marker_path, limits.quiet) {
                    return Decision::KeepUnproven("pre_dispatch_young");
                }
                if !world.owner_quiet(checkout) {
                    return Decision::KeepUnproven("owner_not_idle");
                }
                match world.checkout_use(checkout) {
                    CheckoutUse::Clear => Decision::Remove("pre_dispatch_leaked"),
                    CheckoutUse::InUse => Decision::KeepUnproven("checkout_in_use"),
                    CheckoutUse::Unknown => Decision::KeepUnproven("process_use_unknown"),
                }
            }
        },
    }
}

/// Whether the marker's producer is proven still present: the same PID with
/// the same start token, or its recorded process group present (an absence
/// not confirmed counts as present). Sends no signal.
fn producer_presence(process: &ProcessStartIdentity) -> Presence {
    #[cfg(unix)]
    {
        if process.process_group > 1
            && !crate::gates::gate_process_group_absent(process.process_group)
        {
            return Presence::Present;
        }
        if validate_reconciliation_process_identity(process).is_ok()
            && observe_process_identity(process) == ProcessIdentityObservation::Same
        {
            return Presence::Present;
        }
        Presence::Absent
    }
    #[cfg(not(unix))]
    {
        let _ = process;
        Presence::Present
    }
}

/// Whether a regular file at `path` was last modified at least `age` ago. An
/// unreadable or future mtime is not old.
fn file_older_than(path: &Path, age: Duration) -> bool {
    fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// An orphaned layout is removed only when its marker directory (or lock
/// file, without one) has not changed for the quiet window: nothing was
/// initialized or settled there recently.
fn layout_quiet(marker_dir: &Path, lock_path: &Path, quiet: Duration) -> bool {
    let newest = [marker_dir, lock_path]
        .iter()
        .filter_map(|path| fs::symlink_metadata(path).ok())
        .filter_map(|metadata| metadata.modified().ok())
        .max();
    newest
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= quiet)
}

/// The paths a checkout may have been keyed under: producers key the
/// canonical path, a session may record another spelling of it, and a path
/// that no longer exists cannot be canonicalized, so its parent is.
pub(crate) fn checkout_path_variants(path: &Path) -> Vec<PathBuf> {
    let mut variants = vec![path.to_path_buf()];
    if let Ok(canonical) = path.canonicalize() {
        variants.push(canonical);
    } else if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = parent.canonicalize()
    {
        variants.push(parent.join(name));
    }
    variants.dedup();
    variants
}

/// The runtime-directory key of a checkout path, as producers compute it.
pub(crate) fn key_for_checkout_path(path: &Path) -> String {
    checkout_key(path).unwrap_or_default()
}

/// Remove one gone checkout's layout when its marker directory is empty:
/// the retirement hook. Takes both locks without waiting, re-checks under
/// them that the path is absent and the markers empty, and removes the layout
/// as the whole-inventory pass does. Returns whether a layout was removed.
pub(crate) fn remove_layout_of_gone_checkout(
    primary_root: &Path,
    checkout: &Path,
) -> io::Result<bool> {
    struct NoWorld;
    impl InventoryWorld for NoWorld {
        fn checkout_use(&self, _: &Path) -> CheckoutUse {
            CheckoutUse::Unknown
        }
        fn owner_quiet(&self, _: &Path) -> bool {
            false
        }
        fn session_path_for_key(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn open_session_holds_key(&self, _: &str) -> bool {
            false
        }
    }
    if !cfg!(unix) {
        return Ok(false);
    }
    let Some(runtime_dir) = existing_runtime_directory(primary_root)? else {
        return Ok(false);
    };
    let limits = InventoryLimits {
        quiet: Duration::MAX,
        removal_cap: usize::MAX,
        deadline: None,
        apply: true,
    };
    let mut allow = |_: Option<Instant>| true;
    let mut note = |_: u64| {};
    let mut pacing = InventoryPacing {
        before: &mut allow,
        after: &mut note,
    };
    let mut run = Run {
        runtime_dir: &runtime_dir,
        world: &NoWorld,
        limits: &limits,
        pacing: &mut pacing,
        report: InventoryReport {
            applied: true,
            ..InventoryReport::default()
        },
        stop: false,
    };
    // The caller's session is cleaned, so no open session holds the key.
    for variant in checkout_path_variants(checkout) {
        let key = checkout_key(&variant)?;
        let mut parts = KeyParts::default();
        for (suffix, flag) in [
            (".lock", &mut parts.lock),
            (".init.lock", &mut parts.init),
            (".markers", &mut parts.markers),
        ] {
            *flag = path_exists(&runtime_dir.join(format!("{key}{suffix}")))?;
        }
        if parts.lock || parts.init || parts.markers {
            run.gone_key(&key, &parts, &variant);
        }
    }
    Ok(run.report.layout_removed > 0)
}

impl Run<'_, '_> {
    /// [`Self::key`] for a caller that knows the checkout path and that it is
    /// gone: markers are never touched, only an empty layout is removed.
    fn gone_key(&mut self, key: &str, parts: &KeyParts, checkout: &Path) {
        let init_path = self.runtime_dir.join(format!("{key}.init.lock"));
        let lock_path = self.runtime_dir.join(format!("{key}.lock"));
        let marker_dir = self.runtime_dir.join(format!("{key}.markers"));
        let LockTry::Got(init) = self.try_lock(&init_path, parts.init) else {
            return;
        };
        let lock = match self.try_lock(&lock_path, parts.lock) {
            LockTry::Got(lock) => Some(lock),
            LockTry::Absent => None,
            LockTry::Held | LockTry::Failed => return,
        };
        // Under both locks: still absent, and nothing in the marker directory.
        if !path_is_absent(checkout) {
            return;
        }
        match fs::read_dir(&marker_dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                self.report.failed += 1;
                return;
            }
        }
        self.remove_layout(&marker_dir, &lock_path, &init_path, lock, init);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::{HashMap, HashSet};
    use std::process::{Command, Stdio};

    const QUIET: Duration = Duration::from_secs(3 * 24 * 3600);

    struct MockWorld {
        usage: CheckoutUse,
        quiet: bool,
        paths: HashMap<String, PathBuf>,
        open: HashSet<String>,
        snapshots: Cell<usize>,
    }

    impl MockWorld {
        fn new() -> Self {
            Self {
                usage: CheckoutUse::Clear,
                quiet: true,
                paths: HashMap::new(),
                open: HashSet::new(),
                snapshots: Cell::new(0),
            }
        }
    }

    impl InventoryWorld for MockWorld {
        fn checkout_use(&self, _: &Path) -> CheckoutUse {
            self.snapshots.set(self.snapshots.get() + 1);
            self.usage
        }
        fn owner_quiet(&self, _: &Path) -> bool {
            self.quiet
        }
        fn session_path_for_key(&self, key: &str) -> Option<PathBuf> {
            self.paths.get(key).cloned()
        }
        fn open_session_holds_key(&self, key: &str) -> bool {
            self.open.contains(key)
        }
    }

    struct Fixture {
        primary: tempfile::TempDir,
    }

    struct Keyed {
        checkout: PathBuf,
        locations: ArtifactUseLocations,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                primary: tempfile::tempdir().unwrap(),
            }
        }

        /// A checkout with its layout initialized as a producer would.
        fn checkout(&self, name: &str) -> Keyed {
            let checkout = self.primary.path().join(name);
            fs::create_dir(&checkout).unwrap();
            let locations = ArtifactUseLocations::resolve(self.primary.path(), &checkout).unwrap();
            assert!(locations.initialize_layout(Duration::ZERO).unwrap());
            Keyed {
                checkout,
                locations,
            }
        }

        fn run(&self, world: &MockWorld, apply: bool, removal_cap: usize) -> InventoryReport {
            let limits = InventoryLimits {
                quiet: QUIET,
                removal_cap,
                deadline: None,
                apply,
            };
            let mut allow = |_: Option<Instant>| true;
            let mut note = |_: u64| {};
            let mut pacing = InventoryPacing {
                before: &mut allow,
                after: &mut note,
            };
            reconcile_inventory(self.primary.path(), world, &limits, &mut pacing).unwrap()
        }

        fn apply(&self, world: &MockWorld) -> InventoryReport {
            self.run(world, true, usize::MAX)
        }
    }

    impl Keyed {
        fn marker(&self, nonce: &str, phase: ArtifactUsePhase) -> ArtifactUseMarker {
            let locations = &self.locations;
            ArtifactUseMarker {
                schema_version: LEGACY_MARKER_SCHEMA_VERSION,
                nonce: nonce.into(),
                primary_root: path_text(&locations.primary_root).unwrap(),
                primary_device: locations.primary_identity.device,
                primary_inode: locations.primary_identity.inode,
                primary_volume_uuid: None,
                checkout_root: path_text(&locations.checkout_root).unwrap(),
                checkout_device: locations.checkout_identity.device,
                checkout_inode: locations.checkout_identity.inode,
                checkout_volume_uuid: None,
                checkout_key: locations.checkout_key.clone(),
                session_id: 7,
                invocation_id: "test:7:invocation".into(),
                phase,
                process: None,
            }
        }

        fn write(&self, marker: &ArtifactUseMarker, age: Duration) -> PathBuf {
            let path = self.marker_path(&marker.nonce);
            fs::write(&path, serde_json::to_vec(marker).unwrap()).unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now().checked_sub(age).unwrap())
                .unwrap();
            path
        }

        fn marker_path(&self, nonce: &str) -> PathBuf {
            self.locations.marker_dir.join(format!("{nonce}.json"))
        }

        fn remove_checkout(&self) {
            fs::remove_dir(&self.checkout).unwrap();
        }

        fn layout_present(&self) -> (bool, bool, bool) {
            (
                self.locations.marker_dir.exists(),
                self.locations.lock_path.exists(),
                self.locations.layout_lock_path.exists(),
            )
        }

        fn whole_layout_present(&self) -> bool {
            self.layout_present() == (true, true, true)
        }

        fn layout_gone(&self) -> bool {
            self.layout_present() == (false, false, false)
        }
    }

    /// A child in its own process group, and its identity as a producer's
    /// marker would record it.
    fn live_producer() -> (std::process::Child, ProcessStartIdentity) {
        use std::os::unix::process::CommandExt;
        let child = Command::new("sleep")
            .arg("60")
            .process_group(0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let identity = ProcessStartIdentity::capture(pid, pid).unwrap();
        (child, identity)
    }

    fn exited_producer() -> ProcessStartIdentity {
        let (mut child, identity) = live_producer();
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !crate::gates::gate_process_group_absent(identity.process_group)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        identity
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_live_producers_shared_lock_keeps_its_key() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let admission =
            begin_artifact_use(fixture.primary.path(), &keyed.checkout, 7, "inventory-live")
                .unwrap();
        let ArtifactUseAdmission::Admitted(producer) = admission else {
            panic!("protocol unavailable");
        };
        // Even a vanished checkout does not matter while the lock is held.
        keyed.remove_checkout();
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.kept_live, 1, "{report:?}");
        assert_eq!(report.markers_removed + report.layout_removed, 0);
        assert!(keyed.whole_layout_present());
        assert_eq!(
            fs::read_dir(&keyed.locations.marker_dir).unwrap().count(),
            1
        );
        drop(producer);
        // Released, the pre-dispatch marker of a gone checkout goes.
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 1, "{report:?}");
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_proven_present_producers_marker_on_a_gone_checkout_is_kept() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let (mut child, identity) = live_producer();
        let mut marker = keyed.marker("present", ArtifactUsePhase::Running);
        marker.process = Some(identity);
        let path = keyed.write(&marker, Duration::ZERO);
        keyed.remove_checkout();

        let report = fixture.apply(&MockWorld::new());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(report.kept_producer_alive, 1, "{report:?}");
        assert_eq!(report.markers_removed, 0);
        assert!(path.is_file());
        assert!(
            keyed.whole_layout_present(),
            "a kept marker keeps the layout"
        );
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_exited_producers_marker_on_a_gone_checkout_is_removed() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let mut marker = keyed.marker("exited", ArtifactUsePhase::Running);
        marker.process = Some(exited_producer());
        let path = keyed.write(&marker, Duration::ZERO);
        keyed.remove_checkout();

        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(!path.exists());
        assert!(
            keyed.layout_gone(),
            "the emptied layout of a gone checkout goes too"
        );
    }

    #[test]
    fn a_pre_dispatch_marker_on_a_gone_checkout_is_removed_even_when_young() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("young", ArtifactUsePhase::PreDispatch),
            Duration::ZERO,
        );
        keyed.remove_checkout();

        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(!path.exists());
    }

    #[test]
    fn a_young_pre_dispatch_marker_on_a_live_checkout_is_kept() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("young", ArtifactUsePhase::PreDispatch),
            Duration::from_secs(60),
        );
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 0, "{report:?}");
        assert_eq!(report.kept_unproven, 1);
        assert!(path.is_file());
    }

    #[test]
    fn an_old_pre_dispatch_marker_on_a_live_checkout_goes_when_nothing_uses_it() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("old", ArtifactUsePhase::PreDispatch),
            QUIET + Duration::from_secs(60),
        );
        let world = MockWorld::new();
        let report = fixture.apply(&world);
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(!path.exists());
        assert!(
            keyed.whole_layout_present(),
            "a live checkout keeps its layout"
        );
        assert_eq!(world.snapshots.get(), 1);
    }

    #[test]
    fn an_old_pre_dispatch_marker_stays_while_a_process_uses_the_checkout() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("old", ArtifactUsePhase::PreDispatch),
            QUIET + Duration::from_secs(60),
        );
        let mut world = MockWorld::new();
        world.usage = CheckoutUse::InUse;
        let report = fixture.apply(&world);
        assert_eq!(report.markers_removed, 0, "{report:?}");
        assert!(path.is_file());
        world.usage = CheckoutUse::Unknown;
        let report = fixture.apply(&world);
        assert_eq!(
            report.markers_removed, 0,
            "an incomplete snapshot proves nothing"
        );
        assert!(path.is_file());
    }

    #[test]
    fn an_old_pre_dispatch_marker_stays_while_its_session_is_not_idle() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("old", ArtifactUsePhase::PreDispatch),
            QUIET + Duration::from_secs(60),
        );
        let mut world = MockWorld::new();
        world.quiet = false;
        let report = fixture.apply(&world);
        assert_eq!(report.markers_removed, 0, "{report:?}");
        assert!(path.is_file());
        assert_eq!(
            world.snapshots.get(),
            0,
            "the cheap session check runs before the process snapshot"
        );
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_exited_producers_marker_on_a_live_checkout_is_removed_and_a_present_one_kept() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let mut gone = keyed.marker("exited", ArtifactUsePhase::Running);
        gone.process = Some(exited_producer());
        let gone_path = keyed.write(&gone, Duration::ZERO);
        let (mut child, identity) = live_producer();
        let mut present = keyed.marker("present", ArtifactUsePhase::Running);
        present.process = Some(identity);
        let present_path = keyed.write(&present, Duration::ZERO);
        let without = keyed.marker("no-identity", ArtifactUsePhase::Running);
        let without_path = keyed.write(&without, Duration::ZERO);

        let report = fixture.apply(&MockWorld::new());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(!gone_path.exists());
        assert!(present_path.is_file());
        assert!(without_path.is_file());
        assert_eq!(report.kept_producer_alive, 1);
    }

    #[test]
    fn a_replaced_checkouts_old_marker_goes_and_the_new_checkouts_own_stays() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        // The marker of the earlier checkout object at this path.
        let mut old = keyed.marker("earlier-object", ArtifactUsePhase::PreDispatch);
        old.checkout_inode += 1;
        let old_path = keyed.write(&old, Duration::ZERO);
        // The new checkout's own, young marker.
        let own_path = keyed.write(
            &keyed.marker("this-object", ArtifactUsePhase::PreDispatch),
            Duration::ZERO,
        );

        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(!old_path.exists());
        assert!(own_path.is_file());
        assert!(keyed.whole_layout_present());
        assert!(
            report
                .markers
                .iter()
                .any(|v| v.nonce == "earlier-object" && v.checkout == CheckoutClass::Replaced)
        );
    }

    #[test]
    fn a_layout_goes_only_when_its_checkout_is_gone_and_its_markers_empty() {
        let fixture = Fixture::new();
        // Gone with nothing in the marker directory: the layout goes.
        let gone = fixture.checkout("gone");
        gone.remove_checkout();
        // The checkout is still there and the directory empty: it stays.
        let live = fixture.checkout("live");
        // Gone, but a producer proven present keeps its marker and the layout.
        let held = fixture.checkout("held");
        let (mut child, identity) = live_producer();
        let mut marker = held.marker("present", ArtifactUsePhase::Running);
        marker.process = Some(identity);
        held.write(&marker, Duration::ZERO);
        held.remove_checkout();

        let mut world = MockWorld::new();
        world
            .paths
            .insert(gone.locations.checkout_key.clone(), gone.checkout.clone());
        world
            .paths
            .insert(live.locations.checkout_key.clone(), live.checkout.clone());
        let report = fixture.apply(&world);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(gone.layout_gone(), "{report:?}");
        assert!(live.whole_layout_present());
        assert!(held.whole_layout_present());
        assert_eq!(report.layout_removed, 1, "{report:?}");
    }

    #[test]
    fn a_markerless_gone_key_resolves_its_path_through_the_sessions() {
        let fixture = Fixture::new();
        let gone = fixture.checkout("gone");
        gone.remove_checkout();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(gone.locations.checkout_key.clone(), gone.checkout.clone());
        let report = fixture.apply(&world);
        assert_eq!(report.layout_removed, 1, "{report:?}");
        assert!(gone.layout_gone());
    }

    #[test]
    fn an_open_sessions_key_keeps_its_layout() {
        let fixture = Fixture::new();
        let gone = fixture.checkout("gone");
        gone.remove_checkout();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(gone.locations.checkout_key.clone(), gone.checkout.clone());
        world.open.insert(gone.locations.checkout_key.clone());
        let report = fixture.apply(&world);
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert!(gone.whole_layout_present());
    }

    #[test]
    fn an_orphaned_layout_goes_only_after_the_quiet_window() {
        let fixture = Fixture::new();
        let orphan = fixture.checkout("orphan");
        orphan.remove_checkout();
        // No marker, no session: the path cannot be named. Young: kept.
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert!(orphan.whole_layout_present());
        // Quiet for the window: removed.
        let old = SystemTime::now()
            .checked_sub(QUIET + Duration::from_secs(60))
            .unwrap();
        for path in [&orphan.locations.marker_dir, &orphan.locations.lock_path] {
            fs::File::open(path).unwrap().set_modified(old).unwrap();
        }
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.layout_removed, 1, "{report:?}");
        assert!(orphan.layout_gone());
    }

    #[test]
    fn an_unexpected_entry_or_unreadable_marker_keeps_the_layout() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        fs::write(keyed.locations.marker_dir.join("stray.txt"), b"x").unwrap();
        keyed.remove_checkout();
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert!(keyed.whole_layout_present());

        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        fs::write(keyed.marker_path("garbage"), b"not json").unwrap();
        keyed.remove_checkout();
        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert!(keyed.whole_layout_present());
        assert!(report.kept_unproven >= 1);
    }

    #[test]
    fn a_plan_reports_removals_without_making_them() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let path = keyed.write(
            &keyed.marker("young", ArtifactUsePhase::PreDispatch),
            Duration::ZERO,
        );
        keyed.remove_checkout();
        let report = fixture.run(&MockWorld::new(), false, 0);
        assert!(!report.applied);
        assert_eq!(report.markers_removed, 1);
        assert_eq!(report.layout_removed, 1);
        assert!(path.is_file());
        assert!(keyed.whole_layout_present());
    }

    #[test]
    fn an_applied_pass_removes_at_most_its_cap_and_the_next_continues() {
        let fixture = Fixture::new();
        let keyed: Vec<Keyed> = (0..4)
            .map(|index| {
                let keyed = fixture.checkout(&format!("checkout-{index}"));
                keyed.write(
                    &keyed.marker("leaked", ArtifactUsePhase::PreDispatch),
                    Duration::ZERO,
                );
                keyed.remove_checkout();
                keyed
            })
            .collect();
        let mut world = MockWorld::new();
        for k in &keyed {
            world
                .paths
                .insert(k.locations.checkout_key.clone(), k.checkout.clone());
        }
        // Each key costs 1 marker + 3 layout files.
        let first = fixture.run(&world, true, 5);
        assert!(first.capped, "{first:?}");
        assert!(first.files_removed <= 5, "{first:?}");
        let gone_after_first = keyed.iter().filter(|k| k.layout_gone()).count();
        assert!(gone_after_first < 4);
        let mut rounds = 0;
        while keyed.iter().any(|k| !k.layout_gone()) {
            let report = fixture.run(&world, true, 5);
            assert!(report.files_removed <= 5, "{report:?}");
            rounds += 1;
            assert!(rounds < 10, "the passes make progress");
        }
    }

    #[test]
    fn the_marker_cap_limits_removals_on_live_checkouts() {
        let fixture = Fixture::new();
        let keyed: Vec<Keyed> = (0..4)
            .map(|index| {
                let keyed = fixture.checkout(&format!("checkout-{index}"));
                keyed.write(
                    &keyed.marker("old", ArtifactUsePhase::PreDispatch),
                    QUIET + Duration::from_secs(60),
                );
                keyed
            })
            .collect();
        let report = fixture.run(&MockWorld::new(), true, 2);
        assert_eq!(report.markers_removed, 2, "{report:?}");
        assert!(report.capped);
        let left = keyed
            .iter()
            .filter(|k| k.marker_path("old").exists())
            .count();
        assert_eq!(left, 2);
    }

    #[test]
    fn the_retirement_hook_removes_an_empty_layout_of_a_gone_checkout_only() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        // The checkout is still there: nothing is removed.
        assert!(!remove_layout_of_gone_checkout(fixture.primary.path(), &keyed.checkout).unwrap());
        assert!(keyed.whole_layout_present());
        keyed.remove_checkout();
        // A marker left in it keeps the layout.
        let marker_path = keyed.write(
            &keyed.marker("left", ArtifactUsePhase::PreDispatch),
            Duration::ZERO,
        );
        assert!(!remove_layout_of_gone_checkout(fixture.primary.path(), &keyed.checkout).unwrap());
        assert!(keyed.whole_layout_present());
        fs::remove_file(marker_path).unwrap();
        assert!(remove_layout_of_gone_checkout(fixture.primary.path(), &keyed.checkout).unwrap());
        assert!(keyed.layout_gone());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn the_retirement_hook_leaves_a_layout_whose_lock_is_held() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let ArtifactUseAdmission::Admitted(producer) =
            begin_artifact_use(fixture.primary.path(), &keyed.checkout, 7, "hook-held").unwrap()
        else {
            panic!("protocol unavailable");
        };
        keyed.remove_checkout();
        assert!(!remove_layout_of_gone_checkout(fixture.primary.path(), &keyed.checkout).unwrap());
        assert!(keyed.whole_layout_present());
        drop(producer);
    }

    #[test]
    fn a_producer_after_a_layout_removal_initializes_a_fresh_layout() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        keyed.remove_checkout();
        assert!(remove_layout_of_gone_checkout(fixture.primary.path(), &keyed.checkout).unwrap());
        fs::create_dir(&keyed.checkout).unwrap();
        let ArtifactUseAdmission::Admitted(producer) =
            begin_artifact_use(fixture.primary.path(), &keyed.checkout, 7, "after-removal")
                .unwrap()
        else {
            panic!("protocol unavailable");
        };
        assert!(keyed.whole_layout_present());
        drop(producer);
    }
}

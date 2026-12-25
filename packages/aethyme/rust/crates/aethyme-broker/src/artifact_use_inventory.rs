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
//!   after we drop it, and `verify_named_lock_file` fails; initialization
//!   treats that as a removed layout and starts again against the path;
//! * a producer that opened the checkout lock file before our unlink and
//!   takes it shared afterwards fails the same verification, and admission
//!   initializes again instead of being refused;
//! * a producer between releasing the init lock and opening the lock file
//!   again opens it without creating it (`open_existing_lock_file_nofollow`).
//!   If we removed the layout in that window the open fails `NotFound` and
//!   admission initializes a fresh layout, so a lock file is never created
//!   with no marker directory beside it. Admission only gives up (a
//!   retryable `WouldBlock`) after [`LAYOUT_REINITIALIZE_ATTEMPTS`] removals
//!   in a row. For a Gone checkout the path is also checked absent again
//!   under both locks right before the first unlink, and for a key whose
//!   checkout cannot be named at all (orphaned layout) the marker directory
//!   and lock must be quiet for the whole quiet window.
//!
//! # A volume that is not mounted is not a gone checkout
//!
//! A checkout on an unmounted or missing volume has no path either. A path is
//! Gone only when its parent directory exists and sits on a volume that is
//! proven present: the primary repository's volume, or the device or stable
//! volume UUID the marker (or the session's spawn witness) recorded for the
//! checkout. Otherwise the checkout is `volume_absent`, and its markers and
//! layout stay (counter `artifact_use_reconcile_kept_volume_absent`).
//!
//! # Work under the locks
//!
//! Only quick, local work happens while a key's locks are held. Process
//! proofs (which poll a process group) and the host open-file snapshot are
//! gathered with no lock held, and the pacer's go-ahead is taken before the
//! locks, so an admission that probes a key's init lock never finds it held
//! for a sleep.
//!
//! Unlink order is marker directory, checkout lock, init lock: the init lock
//! stays held until last, so no producer can start initializing a replacement
//! layout in the middle of the removal.

use super::*;
use std::collections::{BTreeMap, HashMap};

#[path = "artifact_use_inventory/candidates.rs"]
mod candidates;
#[path = "artifact_use_inventory/checkout_paths.rs"]
mod checkout_paths;
#[path = "artifact_use_inventory/evidence.rs"]
mod evidence;
#[path = "artifact_use_inventory/gone_checkout_removal.rs"]
mod gone_checkout_removal;
#[path = "artifact_use_inventory/key_visit.rs"]
mod key_visit;
#[path = "artifact_use_inventory/layout_removal.rs"]
mod layout_removal;
#[path = "artifact_use_inventory/marker_reading.rs"]
mod marker_reading;
#[path = "artifact_use_inventory/marker_removal.rs"]
mod marker_removal;
#[path = "artifact_use_inventory/pass.rs"]
mod pass;
#[path = "artifact_use_inventory/quiet.rs"]
mod quiet;
#[path = "artifact_use_inventory/runtime_keys.rs"]
mod runtime_keys;
#[path = "artifact_use_inventory/verdicts.rs"]
mod verdicts;
#[path = "artifact_use_inventory/volume_proof.rs"]
mod volume_proof;

pub(crate) use checkout_paths::checkout_path_variants;
pub(crate) use checkout_paths::key_for_checkout_path;
#[cfg(unix)]
use evidence::gather_evidence;
#[cfg(not(unix))]
use evidence::gather_evidence;
use evidence::needs_process_snapshot;
pub(crate) use gone_checkout_removal::remove_layout_of_gone_checkout;
use marker_reading::checkout_presence;
use marker_reading::path_is_absent;
use marker_reading::read_markers;
pub(crate) use pass::reconcile_inventory;
use quiet::file_older_than;
use quiet::layout_quiet;
use runtime_keys::existing_runtime_directory;
use runtime_keys::list_keys;
use runtime_keys::primary_root_of;
use verdicts::decide;
use verdicts::marker_class_for;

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
    /// Take the host open-file snapshot that [`Self::checkout_use`] judges
    /// with. Called once, before any lock is taken: the snapshot is slow.
    fn prepare_process_use(&self);
    /// Whether any process uses `checkout`, from the prepared snapshot.
    /// `Unknown` when no snapshot was prepared: this never takes one.
    fn checkout_use(&self, checkout: &Path) -> CheckoutUse;
    /// The volumes the broker's records say `key`'s checkout lived on.
    fn recorded_volumes(&self, key: &str) -> Vec<RecordedVolume>;
    /// Whether every session recorded at `checkout` is cleaned or closed, or
    /// has been idle for the quiet window. A checkout no session records is
    /// not quiet: nobody is known to own it.
    fn owner_quiet(&self, checkout: &Path) -> bool;
    /// The checkout path some session records for `key`, whatever its state.
    fn session_path_for_key(&self, key: &str) -> Option<PathBuf>;
    /// Whether an open (not closed, not cleaned) session records `key`.
    fn open_session_holds_key(&self, key: &str) -> bool;
}

/// A volume a record says a checkout lived on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RecordedVolume {
    pub(crate) device: u64,
    pub(crate) uuid: Option<[u8; 16]>,
}

/// What bounds one pass and whether it changes anything.
pub(crate) struct InventoryLimits {
    /// Start at the first key not before this one, then wrap: a pass that
    /// stopped at its cap resumes where it stopped, so keys at the front
    /// that cost a lot can never starve the rest.
    pub(crate) start_at: Option<String>,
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
    /// The path is missing and its volume is not proven present: the
    /// checkout may be on an unmounted volume.
    VolumeAbsent,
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
    /// Layouts of existing checkouts that had a lock and no marker
    /// directory, whose directory was recreated (or would be, planned).
    pub(crate) layout_repaired: u64,
    /// Lock-only layouts of existing checkouts kept because neither a clear
    /// process snapshot nor a quiet owner without contrary use proved the
    /// checkout idle.
    pub(crate) kept_repair_unproven: u64,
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
    /// Keys whose checkout path is missing without its volume being proven
    /// present; their markers and layout were kept.
    pub(crate) kept_volume_absent: u64,
    /// Where the next pass starts when this one stopped early.
    pub(crate) next_start: Option<String>,
    /// Every marker verdict counted by phase, checkout class, action and
    /// reason, complete whatever the cap on `markers`.
    pub(crate) breakdown: Vec<BreakdownCount>,
    pub(crate) markers: Vec<MarkerVerdict>,
    pub(crate) markers_truncated: bool,
}

/// How many markers had one verdict.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct BreakdownCount {
    pub(crate) phase: &'static str,
    pub(crate) checkout: CheckoutClass,
    pub(crate) action: VerdictAction,
    pub(crate) reason: &'static str,
    pub(crate) count: u64,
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

/// What the process proofs say about one marker's producer, gathered with no
/// lock held. A process proven gone stays gone, so the proof is still good
/// under the locks; a producer that has exited since is merely kept this run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Evidence {
    /// The recorded process and its group are both proven gone
    /// ([`process_and_group_proven_gone`]): the only proof that removes.
    proven_gone: bool,
    /// The recorded PID still has the recorded start token.
    same_alive: bool,
}

struct Run<'a, 'p> {
    runtime_dir: &'a Path,
    world: &'a dyn InventoryWorld,
    limits: &'a InventoryLimits,
    pacing: &'a mut InventoryPacing<'p>,
    report: InventoryReport,
    stop: bool,
    /// Device of the primary repository's directory: its volume is present.
    primary_device: u64,
    /// Files the pacer granted permits for, for the key being processed, and
    /// how many of them have been removed. An applied pass removes no file
    /// beyond its permits: the plan that earned them was read before the
    /// locks, and the decision under the locks may exceed it.
    permits: u64,
    key_removed: u64,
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

enum LockTry {
    Got(super::super::ExclusiveFileLock),
    Held,
    Failed,
    Absent,
}

enum CheckoutPresence {
    /// The path is missing and its parent directory is on a present volume.
    Gone,
    Exists(DirectoryIdentity),
    /// The path is missing and nothing proves its volume is mounted.
    VolumeAbsent,
    Unknown,
}

/// What proves a missing path's volume is present.
struct VolumeEvidence {
    /// Device of the primary repository's directory.
    primary_device: u64,
    /// Volumes the checkout was recorded on (markers, spawn witnesses).
    recorded: Vec<RecordedVolume>,
    /// The caller itself just removed the checkout, so an existing parent
    /// directory is proof enough (the retirement hook).
    trust_existing_parent: bool,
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
        /// How many of the first `open_session_holds_key` calls answer yes.
        open_first: Cell<u32>,
        volumes: HashMap<String, Vec<RecordedVolume>>,
        /// How often the snapshot was prepared, and how often judged with.
        prepared: Cell<usize>,
        consulted: Cell<usize>,
        /// Run at the snapshot's preparation, to observe the locks then.
        on_prepare: Option<Box<dyn Fn()>>,
    }

    impl MockWorld {
        fn new() -> Self {
            Self {
                usage: CheckoutUse::Clear,
                quiet: true,
                paths: HashMap::new(),
                open: HashSet::new(),
                open_first: Cell::new(0),
                volumes: HashMap::new(),
                prepared: Cell::new(0),
                consulted: Cell::new(0),
                on_prepare: None,
            }
        }
    }

    impl InventoryWorld for MockWorld {
        fn prepare_process_use(&self) {
            self.prepared.set(self.prepared.get() + 1);
            if let Some(observe) = &self.on_prepare {
                observe();
            }
        }
        fn checkout_use(&self, _: &Path) -> CheckoutUse {
            self.consulted.set(self.consulted.get() + 1);
            if self.prepared.get() == 0 {
                return CheckoutUse::Unknown;
            }
            self.usage
        }
        fn recorded_volumes(&self, key: &str) -> Vec<RecordedVolume> {
            self.volumes.get(key).cloned().unwrap_or_default()
        }
        fn owner_quiet(&self, _: &Path) -> bool {
            self.quiet
        }
        fn session_path_for_key(&self, key: &str) -> Option<PathBuf> {
            self.paths.get(key).cloned()
        }
        fn open_session_holds_key(&self, key: &str) -> bool {
            if self.open_first.get() > 0 {
                self.open_first.set(self.open_first.get() - 1);
                return true;
            }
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
            self.run_from(world, apply, removal_cap, None)
        }

        fn run_from(
            &self,
            world: &MockWorld,
            apply: bool,
            removal_cap: usize,
            start_at: Option<String>,
        ) -> InventoryReport {
            let limits = InventoryLimits {
                start_at,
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
        assert_eq!(world.prepared.get(), 1);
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
            world.consulted.get(),
            0,
            "the cheap session check runs before the process snapshot is judged with"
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

    // ---- A volume that is not mounted is not a gone checkout. ----

    #[test]
    fn a_checkout_under_a_missing_parent_keeps_its_markers_and_layout() {
        let fixture = Fixture::new();
        // The checkout lives under a directory that stands in for a mount.
        let mount = fixture.primary.path().join("mount");
        fs::create_dir(&mount).unwrap();
        let checkout = mount.join("checkout");
        fs::create_dir(&checkout).unwrap();
        let locations = ArtifactUseLocations::resolve(fixture.primary.path(), &checkout).unwrap();
        assert!(locations.initialize_layout(Duration::ZERO).unwrap());
        let keyed = Keyed {
            checkout: checkout.clone(),
            locations,
        };
        let path = keyed.write(
            &keyed.marker("leaked", ArtifactUsePhase::PreDispatch),
            Duration::ZERO,
        );
        // The "volume" goes away, parent and all.
        fs::remove_dir_all(&mount).unwrap();

        let report = fixture.apply(&MockWorld::new());
        assert_eq!(report.markers_removed, 0, "{report:?}");
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert_eq!(report.kept_volume_absent, 1, "{report:?}");
        assert!(path.is_file());
        assert!(keyed.whole_layout_present());
        assert!(
            report
                .breakdown
                .iter()
                .any(|entry| entry.checkout == CheckoutClass::VolumeAbsent
                    && entry.reason == "volume_absent")
        );
        // The same key with no marker resolves through a session path and
        // is kept the same way.
        fs::remove_file(path).unwrap();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), checkout);
        let report = fixture.apply(&world);
        assert_eq!(report.layout_removed, 0, "{report:?}");
        assert!(keyed.whole_layout_present());
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_path_is_gone_only_on_a_volume_the_evidence_proves() {
        use std::os::unix::fs::MetadataExt;
        let primary = tempfile::tempdir().unwrap();
        let primary_device = fs::metadata(primary.path()).unwrap().dev();
        let other = Path::new("/dev");
        let other_device = fs::metadata(other).unwrap().dev();
        if other_device == primary_device {
            return;
        }
        let missing = other.join("aethyme-artifact-use-missing-checkout");
        assert!(!missing.exists());
        let evidence = |recorded: Vec<RecordedVolume>, trust: bool| VolumeEvidence {
            primary_device,
            recorded,
            trust_existing_parent: trust,
        };
        // Another volume's existing parent, with nothing recorded for it.
        assert!(matches!(
            checkout_presence(&missing, &evidence(Vec::new(), false)),
            CheckoutPresence::VolumeAbsent
        ));
        // A recorded device that is not that volume proves nothing.
        assert!(matches!(
            checkout_presence(
                &missing,
                &evidence(
                    vec![RecordedVolume {
                        device: other_device + 1,
                        uuid: None
                    }],
                    false
                )
            ),
            CheckoutPresence::VolumeAbsent
        ));
        // The volume the checkout was recorded on, present again.
        assert!(matches!(
            checkout_presence(
                &missing,
                &evidence(
                    vec![RecordedVolume {
                        device: other_device,
                        uuid: None
                    }],
                    false
                )
            ),
            CheckoutPresence::Gone
        ));
        // The primary repository's own volume.
        assert!(matches!(
            checkout_presence(&primary.path().join("gone"), &evidence(Vec::new(), false)),
            CheckoutPresence::Gone
        ));
        // A parent that is itself missing proves nothing, whoever vouches.
        assert!(matches!(
            checkout_presence(&primary.path().join("a/b"), &evidence(Vec::new(), true)),
            CheckoutPresence::VolumeAbsent
        ));
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_spelling_of_an_absent_checkout_maps_to_the_canonical_key() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().canonicalize().unwrap().join("real-parent");
        fs::create_dir(&real).unwrap();
        let link_parent = root.path().join("link-parent");
        std::os::unix::fs::symlink(&real, &link_parent).unwrap();
        // A checkout recorded through the link, absent now.
        let spelled = link_parent.join("checkout");
        let canonical = real.join("checkout");
        let keys = checkout_path_variants(&spelled)
            .iter()
            .map(|variant| key_for_checkout_path(variant))
            .collect::<Vec<_>>();
        assert!(
            keys.contains(&key_for_checkout_path(&canonical)),
            "{keys:?}"
        );
        // A link to a target that is itself absent.
        let dangling = root.path().join("dangling");
        std::os::unix::fs::symlink(real.join("target-gone"), &dangling).unwrap();
        let keys = checkout_path_variants(&dangling)
            .iter()
            .map(|variant| key_for_checkout_path(variant))
            .collect::<Vec<_>>();
        assert!(
            keys.contains(&key_for_checkout_path(&real.join("target-gone"))),
            "{keys:?}"
        );
    }

    // ---- Presence proofs: only proven gone removes. ----

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_unprovable_producer_identity_keeps_its_marker_on_a_gone_checkout() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let mut invalid_group = keyed.marker("invalid-group", ArtifactUsePhase::Running);
        let mut identity = exited_producer();
        identity.process_group = 1;
        invalid_group.process = Some(identity.clone());
        let invalid_group_path = keyed.write(&invalid_group, Duration::ZERO);
        let mut no_token = keyed.marker("no-token", ArtifactUsePhase::Running);
        let mut identity = exited_producer();
        identity.start_time = None;
        no_token.process = Some(identity);
        let no_token_path = keyed.write(&no_token, Duration::ZERO);
        let mut proven = keyed.marker("proven", ArtifactUsePhase::Running);
        proven.process = Some(exited_producer());
        let proven_path = keyed.write(&proven, Duration::ZERO);
        let without = keyed.marker("running-no-identity", ArtifactUsePhase::Running);
        let without_path = keyed.write(&without, Duration::ZERO);
        keyed.remove_checkout();

        let report = fixture.apply(&MockWorld::new());
        assert!(invalid_group_path.is_file(), "{report:?}");
        assert!(no_token_path.is_file(), "{report:?}");
        assert!(without_path.is_file(), "{report:?}");
        assert!(!proven_path.exists(), "{report:?}");
        assert_eq!(report.markers_removed, 1, "{report:?}");
        assert!(keyed.whole_layout_present());
    }

    // ---- Nothing slow happens while a key's locks are held. ----

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn the_process_snapshot_is_taken_before_any_key_lock() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        keyed.write(
            &keyed.marker("old", ArtifactUsePhase::PreDispatch),
            QUIET + Duration::from_secs(60),
        );
        let locks = [
            keyed.locations.lock_path.clone(),
            keyed.locations.layout_lock_path.clone(),
        ];
        let mut world = MockWorld::new();
        world.on_prepare = Some(Box::new(move || {
            for path in &locks {
                let file = open_existing_lock_readwrite(path).unwrap();
                assert!(
                    crate::file_lock::ExclusiveFileLock::try_acquire(file)
                        .unwrap()
                        .is_some(),
                    "a key lock was held while the snapshot was prepared"
                );
            }
        }));
        let report = fixture.apply(&world);
        assert_eq!(world.prepared.get(), 1);
        assert_eq!(report.markers_removed, 1, "{report:?}");
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn the_pacer_is_asked_before_a_keys_locks_are_taken() {
        let fixture = Fixture::new();
        let keys: Vec<Keyed> = (0..3)
            .map(|index| {
                let keyed = fixture.checkout(&format!("checkout-{index}"));
                keyed.remove_checkout();
                keyed
            })
            .collect();
        let mut world = MockWorld::new();
        for keyed in &keys {
            world
                .paths
                .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        }
        let init_locks: Vec<PathBuf> = keys
            .iter()
            .map(|keyed| keyed.locations.layout_lock_path.clone())
            .collect();
        let asked = Cell::new(0_u32);
        let limits = InventoryLimits {
            start_at: None,
            quiet: QUIET,
            removal_cap: usize::MAX,
            deadline: None,
            apply: true,
        };
        let mut before = |_: Option<Instant>| {
            asked.set(asked.get() + 1);
            // Whatever the pacer does here (it may sleep), no key lock is held.
            for path in &init_locks {
                // An earlier key's layout is gone by now; nothing to hold.
                let Ok(file) = open_existing_lock_readwrite(path) else {
                    continue;
                };
                assert!(
                    crate::file_lock::ExclusiveFileLock::try_acquire(file)
                        .unwrap()
                        .is_some(),
                    "a key lock was held while the pacer was asked"
                );
            }
            true
        };
        let mut after = |_: u64| {};
        let mut pacing = InventoryPacing {
            before: &mut before,
            after: &mut after,
        };
        let report =
            reconcile_inventory(fixture.primary.path(), &world, &limits, &mut pacing).unwrap();
        assert_eq!(report.layout_removed, 3, "{report:?}");
        assert_eq!(
            asked.get(),
            9,
            "one permit per planned file: three keys of three files"
        );
    }

    /// An applied run whose pacer counts the permits it grants.
    fn run_counting_permits(
        fixture: &Fixture,
        world: &MockWorld,
        removal_cap: usize,
    ) -> (InventoryReport, u32) {
        let asked = Cell::new(0_u32);
        let limits = InventoryLimits {
            start_at: None,
            quiet: QUIET,
            removal_cap,
            deadline: None,
            apply: true,
        };
        let mut before = |_: Option<Instant>| {
            asked.set(asked.get() + 1);
            true
        };
        let mut after = |_: u64| {};
        let mut pacing = InventoryPacing {
            before: &mut before,
            after: &mut after,
        };
        let report =
            reconcile_inventory(fixture.primary.path(), world, &limits, &mut pacing).unwrap();
        (report, asked.get())
    }

    #[test]
    fn keys_with_nothing_to_delete_take_no_permit_and_no_slot() {
        let fixture = Fixture::new();
        let mut world = MockWorld::new();
        let live: Vec<Keyed> = (0..3)
            .map(|index| fixture.checkout(&format!("live-{index}")))
            .collect();
        for keyed in &live {
            world
                .paths
                .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        }
        let (report, asked) = run_counting_permits(&fixture, &world, usize::MAX);
        assert_eq!(report.examined, 3, "{report:?}");
        assert_eq!(report.files_removed, 0, "{report:?}");
        assert_eq!(
            asked, 0,
            "no key had anything to delete: no permit, no slot"
        );
        assert!(live.iter().all(Keyed::whole_layout_present));
        // One key that does have something to delete asks, and only for it.
        let gone = fixture.checkout("gone");
        gone.remove_checkout();
        world
            .paths
            .insert(gone.locations.checkout_key.clone(), gone.checkout.clone());
        let (report, asked) = run_counting_permits(&fixture, &world, usize::MAX);
        assert_eq!(report.layout_removed, 1, "{report:?}");
        assert_eq!(asked, 3, "the three live keys asked nothing");
    }

    #[test]
    fn a_key_is_charged_one_permit_per_planned_file() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("many");
        for index in 0..5 {
            keyed.write(
                &keyed.marker(&format!("m{index}"), ArtifactUsePhase::PreDispatch),
                Duration::ZERO,
            );
        }
        keyed.remove_checkout();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        let (report, asked) = run_counting_permits(&fixture, &world, usize::MAX);
        assert_eq!(report.files_removed, 8, "{report:?}");
        assert_eq!(asked, 8, "five markers and three layout files");
    }

    #[test]
    fn a_live_checkouts_lock_without_a_marker_directory_is_repaired() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("stuck");
        fs::remove_dir(&keyed.locations.marker_dir).unwrap();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        // Every admission refuses it.
        assert!(keyed.locations.initialize_layout(Duration::ZERO).is_err());
        let plan = fixture.run(&world, false, 0);
        assert_eq!(plan.layout_repaired, 1, "{plan:?}");
        assert!(
            !keyed.locations.marker_dir.exists(),
            "a plan repairs nothing"
        );
        let report = fixture.apply(&world);
        assert_eq!(report.layout_repaired, 1, "{report:?}");
        assert_eq!(report.failed, 0, "{report:?}");
        assert!(keyed.whole_layout_present());
        assert!(
            keyed.locations.initialize_layout(Duration::ZERO).unwrap(),
            "the next admission initializes the layout"
        );
        let again = fixture.apply(&world);
        assert_eq!(again.layout_repaired, 0, "{again:?}");
    }

    #[test]
    fn a_held_lock_is_never_repaired() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("busy");
        fs::remove_dir(&keyed.locations.marker_dir).unwrap();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        let held = crate::file_lock::SharedFileLock::try_acquire(
            open_existing_lock_readwrite(&keyed.locations.lock_path).unwrap(),
        )
        .unwrap()
        .unwrap();
        let report = fixture.apply(&world);
        assert_eq!(report.layout_repaired, 0, "{report:?}");
        assert_eq!(report.kept_live, 1, "{report:?}");
        assert!(!keyed.locations.marker_dir.exists());
        drop(held);
    }

    #[test]
    fn a_removal_the_plan_did_not_foresee_is_refused_and_resumes() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("raced");
        for index in 0..2 {
            keyed.write(
                &keyed.marker(&format!("m{index}"), ArtifactUsePhase::PreDispatch),
                Duration::ZERO,
            );
        }
        keyed.remove_checkout();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        // The plan sees an open session on the key (so no layout to remove);
        // by the time the locks are held it has closed.
        world.open_first.set(1);
        let (report, asked) = run_counting_permits(&fixture, &world, usize::MAX);
        assert_eq!(
            asked, 2,
            "the plan foresaw the two markers only: {report:?}"
        );
        assert_eq!(report.markers_removed, 2, "{report:?}");
        assert_eq!(
            report.layout_removed, 0,
            "the layout was not planned, so it has no permits: {report:?}"
        );
        assert_eq!(report.files_removed, 2, "{report:?}");
        assert!(report.capped, "{report:?}");
        assert_eq!(
            report.next_start.as_deref(),
            Some(keyed.locations.checkout_key.as_str()),
            "the next pass resumes at the key"
        );
        assert_eq!(keyed.layout_present(), (true, true, true));
        // The next pass plans the layout afresh and removes it with permits.
        let (report, asked) = run_counting_permits(&fixture, &world, usize::MAX);
        assert_eq!(report.layout_removed, 1, "{report:?}");
        assert_eq!(asked, 3, "{report:?}");
        assert!(keyed.layout_gone());
    }

    /// An applied pass over a live checkout whose lock has no marker
    /// directory, with the given owner and snapshot; whether it was repaired.
    fn lock_only_repaired(owner_quiet: bool, usage: CheckoutUse) -> bool {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("lock-only");
        fs::remove_dir(&keyed.locations.marker_dir).unwrap();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        world.quiet = owner_quiet;
        world.usage = usage;
        let report = fixture.apply(&world);
        assert_eq!(report.failed, 0, "{report:?}");
        let repaired = report.layout_repaired == 1;
        assert_eq!(
            report.kept_repair_unproven,
            u64::from(!repaired),
            "{report:?}"
        );
        assert_eq!(keyed.locations.marker_dir.exists(), repaired);
        repaired
    }

    #[test]
    fn a_quiet_owner_with_an_unknown_snapshot_is_repaired() {
        assert!(lock_only_repaired(true, CheckoutUse::Unknown));
    }

    #[test]
    fn a_quiet_owner_with_a_snapshot_showing_use_is_kept() {
        assert!(!lock_only_repaired(true, CheckoutUse::InUse));
    }

    #[test]
    fn an_active_owner_with_a_clear_snapshot_is_repaired() {
        assert!(lock_only_repaired(false, CheckoutUse::Clear));
    }

    #[test]
    fn an_active_owner_without_a_clear_snapshot_is_kept() {
        assert!(!lock_only_repaired(false, CheckoutUse::Unknown));
        assert!(!lock_only_repaired(false, CheckoutUse::InUse));
    }

    #[test]
    fn a_lock_only_key_whose_checkout_is_gone_needs_no_snapshot() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("lock-only-gone");
        fs::remove_dir(&keyed.locations.marker_dir).unwrap();
        keyed.remove_checkout();
        let mut world = MockWorld::new();
        world
            .paths
            .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        let report = fixture.apply(&world);
        assert_eq!(report.layout_removed, 1, "{report:?}");
        assert_eq!(world.prepared.get(), 0, "no snapshot for a gone checkout");
        // An existing checkout of the same shape does take it.
        let live = fixture.checkout("lock-only-live");
        fs::remove_dir(&live.locations.marker_dir).unwrap();
        world
            .paths
            .insert(live.locations.checkout_key.clone(), live.checkout.clone());
        fixture.apply(&world);
        assert_eq!(world.prepared.get(), 1);
    }

    // ---- Resuming, and a complete breakdown. ----

    #[test]
    fn a_capped_pass_resumes_at_its_key_and_wraps() {
        let fixture = Fixture::new();
        let keys: Vec<Keyed> = (0..6)
            .map(|index| {
                let keyed = fixture.checkout(&format!("checkout-{index}"));
                keyed.remove_checkout();
                keyed
            })
            .collect();
        let mut world = MockWorld::new();
        for keyed in &keys {
            world
                .paths
                .insert(keyed.locations.checkout_key.clone(), keyed.checkout.clone());
        }
        // A layout is three files (marker directory, lock, init lock): a cap
        // of 4 holds one.
        let first = fixture.run_from(&world, true, 4, None);
        assert!(first.capped, "{first:?}");
        assert_eq!(first.layout_removed, 1, "{first:?}");
        let resume = first
            .next_start
            .clone()
            .expect("a capped pass records where it stopped");
        let mut order: Vec<&str> = keys
            .iter()
            .map(|keyed| keyed.locations.checkout_key.as_str())
            .collect();
        order.sort_unstable();
        let removed_first = keys.iter().find(|keyed| keyed.layout_gone()).unwrap();
        assert_eq!(removed_first.locations.checkout_key, order[0]);
        assert_eq!(
            resume, order[1],
            "the next pass starts at the key that did not fit"
        );
        // Starting mid-list starts at the key given, and still reaches the
        // keys before it.
        let last_key = order[order.len() - 1].to_owned();
        let from_last = fixture.run_from(&world, true, 3, Some(last_key.clone()));
        assert_eq!(from_last.layout_removed, 1, "{from_last:?}");
        let last = keys
            .iter()
            .find(|keyed| keyed.locations.checkout_key == last_key)
            .unwrap();
        assert!(last.layout_gone(), "the pass began at the key it was given");
        let report = fixture.run_from(&world, true, usize::MAX, Some(last_key));
        assert!(!report.capped, "{report:?}");
        assert!(keys.iter().all(Keyed::layout_gone));
    }

    #[test]
    fn the_breakdown_counts_every_marker_whatever_the_verdict_cap() {
        let fixture = Fixture::new();
        let mut total = 0_u64;
        let mut all = Vec::new();
        for index in 0..3 {
            let keyed = fixture.checkout(&format!("checkout-{index}"));
            for marker in 0..200 {
                keyed.write(
                    &keyed.marker(&format!("m{marker}"), ArtifactUsePhase::PreDispatch),
                    Duration::ZERO,
                );
                total += 1;
            }
            keyed.remove_checkout();
            all.push(keyed);
        }
        let report = fixture.run(&MockWorld::new(), false, 0);
        assert_eq!(report.markers.len(), MAX_REPORTED_VERDICTS);
        assert!(report.markers_truncated);
        assert_eq!(
            report
                .breakdown
                .iter()
                .map(|entry| entry.count)
                .sum::<u64>(),
            total
        );
        assert_eq!(report.breakdown.len(), 1, "{:?}", report.breakdown);
        assert_eq!(report.breakdown[0].reason, "checkout_gone");
    }

    // ---- Admission against a layout removal. ----

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_layout_removed_between_initialization_and_the_lock_open_is_initialized_again() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let layout = [
            keyed.locations.lock_path.clone(),
            keyed.locations.layout_lock_path.clone(),
        ];
        let marker_dir = keyed.locations.marker_dir.clone();
        let fired = std::rc::Rc::new(Cell::new(false));
        let seen = fired.clone();
        AFTER_LAYOUT_INITIALIZED.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                if seen.replace(true) {
                    return;
                }
                // What a reconciler's removal does, in the window.
                fs::remove_dir(&marker_dir).unwrap();
                for path in &layout {
                    fs::remove_file(path).unwrap();
                }
            }));
        });
        let admission =
            begin_artifact_use(fixture.primary.path(), &keyed.checkout, 7, "removed-window");
        AFTER_LAYOUT_INITIALIZED.with(|hook| *hook.borrow_mut() = None);
        let ArtifactUseAdmission::Admitted(producer) = admission.unwrap() else {
            panic!("protocol unavailable");
        };
        assert!(fired.get());
        assert!(keyed.whole_layout_present());
        assert_eq!(
            fs::read_dir(&keyed.locations.marker_dir).unwrap().count(),
            1
        );
        drop(producer);
        // And the layout is not a lock with no marker directory.
        assert!(begin_artifact_use(fixture.primary.path(), &keyed.checkout, 7, "again").is_ok());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_reclaimer_that_loses_its_layout_in_the_window_reports_contention() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let layout = [
            keyed.locations.lock_path.clone(),
            keyed.locations.layout_lock_path.clone(),
        ];
        let marker_dir = keyed.locations.marker_dir.clone();
        AFTER_LAYOUT_INITIALIZED.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                fs::remove_dir(&marker_dir).unwrap();
                for path in &layout {
                    fs::remove_file(path).unwrap();
                }
            }));
        });
        let outcome = try_artifact_use_reclaimer(fixture.primary.path(), &keyed.checkout);
        AFTER_LAYOUT_INITIALIZED.with(|hook| *hook.borrow_mut() = None);
        assert!(matches!(
            outcome.unwrap(),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)
        ));
        assert!(
            !keyed.locations.lock_path.exists(),
            "an open that must not create left no lock behind"
        );
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_initializer_polling_while_the_init_lock_is_removed_still_admits() {
        let fixture = Fixture::new();
        let keyed = fixture.checkout("checkout");
        let init = crate::file_lock::ExclusiveFileLock::try_acquire(
            open_existing_lock_readwrite(&keyed.locations.layout_lock_path).unwrap(),
        )
        .unwrap()
        .expect("the layout is idle");
        let primary = fixture.primary.path().to_path_buf();
        let checkout = keyed.checkout.clone();
        let waiter = std::thread::spawn(move || {
            begin_artifact_use(&primary, &checkout, 7, "waiting-initializer")
        });
        std::thread::sleep(Duration::from_millis(200));
        // The reconciler's removal: init lock unlinked while held, then dropped.
        fs::remove_file(&keyed.locations.layout_lock_path).unwrap();
        drop(init);
        let ArtifactUseAdmission::Admitted(producer) = waiter.join().unwrap().unwrap() else {
            panic!("protocol unavailable");
        };
        assert!(keyed.whole_layout_present());
        drop(producer);
    }
}

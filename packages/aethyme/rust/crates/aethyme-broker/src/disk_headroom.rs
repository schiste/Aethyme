//! Refusing to start a gate that cannot fit its build.
//!
//! A full disk does not surface as "disk full". It surfaces as
//! `ld: write() failed, errno=28`, then `cached cgu … should have an object
//! file, but doesn't`, then a poisoned test-binary cache, then ten unrelated
//! test failures. Worse, that outcome is recorded as a **gate verdict** and
//! returned from cache on the next attempt, so the failure outlives the
//! condition that caused it and a retry cannot clear it.
//!
//! Observed on this repository: a release submit failed with ten test failures
//! in `ai_ready_cli`; the same tree passed in 555s once space was reclaimed and
//! the cached verdict bypassed. Nothing in that chain named the disk.
//!
//! So the check is not an optimisation. It is the difference between a
//! diagnosable refusal and a plausible, cacheable lie.

mod directory_usage;
mod gibibytes;
mod refusal;
mod simulated;
mod urgency;
mod volume;
mod volume_for;

pub(crate) use directory_usage::directory_usage_best_effort;
pub(crate) use directory_usage::directory_usage_bounded;
pub(crate) use directory_usage::directory_usage_without_following_links;
pub(crate) use gibibytes::format_gibibytes;
use gibibytes::gibibytes;
pub use refusal::refusal;
pub use refusal::refusal_with_gate_cache;
pub(crate) use refusal::refusal_with_headroom;
pub(crate) use refusal::refusal_with_headroom_and_gate_cache;
use simulated::simulated_available_bytes;
#[cfg(test)]
use simulated::simulated_available_bytes_from;
use simulated::simulated_available_inodes;
#[cfg(test)]
use simulated::simulated_available_inodes_from;
#[cfg(test)]
use urgency::sweep_urgency;
pub(crate) use urgency::sweep_urgency_with_inodes;
pub use volume::available_bytes;
pub(crate) use volume::available_headroom;
pub(crate) use volume::available_headroom_at_or_above;
#[cfg(test)]
use volume::headroom_from_counts;
pub(crate) use volume_for::available_bytes_for;
pub(crate) use volume_for::available_headroom_at_or_above_for;
pub(crate) use volume_for::available_headroom_for;

/// Free bytes a gate should have before it is allowed to start.
///
/// A debug build of this workspace is several gigabytes, and cargo writes
/// incremental state before it links. Eight is chosen to refuse while there is
/// still room to *act* -- reclaiming needs the tooling to run.
pub const DEFAULT_GATE_HEADROOM_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Free inodes a gate should have before it is allowed to start.
///
/// A single dependency install can create tens of thousands of entries. Keep a
/// reserve large enough for the broker and recovery tools to keep working.
pub const MIN_GATE_HEADROOM_INODES: u64 = 100_000;

/// Free space on a filesystem, captured in one statvfs call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiskHeadroom {
    pub bytes: u64,
    /// `None` when the filesystem keeps no inode count. btrfs and an
    /// unlimited tmpfs report zero total inodes, and zero free out of zero
    /// total means "not counted", not "full".
    pub inodes: Option<u64>,
}

/// Filesystem objects and their logical byte sizes below a path.
///
/// Inodes count directory entries and files without following symlinks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DirectoryUsage {
    pub bytes: u64,
    pub inodes: u64,
}

/// Test-only: the free space, in bytes, every headroom decision for a
/// throwaway repository reads instead of the host's.
///
/// Without it the suite measures the machine it runs on: below 8 GiB free,
/// gates refuse, `status` grows a `host.gate-headroom` row and a configured
/// worktree root falls back, so some twenty unrelated tests fail on a full
/// disk and pass once space is freed. `.cargo/config.toml` sets a generous
/// value for every test; a test of the refusal itself sets a low one.
///
/// Honoured only for a repository under the system temporary directory, the
/// same narrowing as the gate-trust escape: `.cargo/config.toml` also reaches
/// `cargo run`, and an environment variable must not be able to admit a gate
/// on a real checkout whose disk is full.
pub const TEST_AVAILABLE_BYTES_ENV: &str = "AETHYME_TEST_AVAILABLE_BYTES";

pub const TEST_AVAILABLE_INODES_ENV: &str = "AETHYME_TEST_AVAILABLE_INODES";

/// How hard the autonomous sweep should work right now.
///
/// Derived from the same fact the gate refuses on, so the two cannot disagree
/// about whether the disk is in trouble. A fixed budget spends the same five
/// seconds a day whether the volume is at 40% or about to refuse every gate,
/// which is the state that actually needs the work done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepUrgency {
    /// Free space is above the threshold a gate needs; keep the light touch.
    Routine,
    /// Free space is already below what a gate requires to start. Reclaiming
    /// is now the thing standing between this machine and refused work.
    Pressured,
}

/// What a refusing gate knows about its repository's gate cache.
#[derive(Debug, Clone, Copy)]
pub struct GateCacheUsage<'a> {
    /// `<host cache>/gates/<repository key>`.
    pub root: &'a std::path::Path,
    /// Every entry under `root`.
    pub total_bytes: u64,
    pub total_inodes: u64,
    /// The cache key this gate uses: the entry gc plan keeps as active.
    pub active_key: &'a str,
    pub active_bytes: u64,
    pub active_inodes: u64,
}

#[cfg(test)]
mod tests {

    /// The sweep must react to the same fact the gate refuses on, or the two
    /// disagree about whether the disk is in trouble.
    #[test]
    fn pressure_tracks_the_threshold_a_gate_refuses_at() {
        let required = DEFAULT_GATE_HEADROOM_BYTES;
        assert_eq!(
            sweep_urgency(Some(required - 1), required),
            SweepUrgency::Pressured
        );
        assert_eq!(
            sweep_urgency(Some(required), required),
            SweepUrgency::Routine,
            "exactly enough headroom is not pressure"
        );
        // Same input that makes `refusal` fire must make the sweep hurry.
        assert!(refusal(Some(required - 1), required).is_some());
    }

    /// Unknown headroom is not an emergency. A failed statvfs would otherwise
    /// put every machine into the aggressive cadence permanently.
    #[test]
    fn unknown_headroom_stays_routine() {
        assert_eq!(
            sweep_urgency(None, DEFAULT_GATE_HEADROOM_BYTES),
            SweepUrgency::Routine
        );
        assert!(refusal(None, DEFAULT_GATE_HEADROOM_BYTES).is_none());
    }

    /// Pressure has to actually change the work done, not just the label.
    #[test]
    fn pressure_widens_the_budget_and_shortens_the_interval() {
        let routine = SweepUrgency::Routine;
        let pressured = SweepUrgency::Pressured;
        assert_eq!(routine.budget_scale(), 1);
        assert_eq!(routine.interval_divisor(), 1);
        assert!(pressured.budget_scale() > routine.budget_scale());
        assert!(pressured.interval_divisor() > routine.interval_divisor());

        // 5s/24h routine becomes a minute, hourly.
        assert_eq!(5_000_u64 * pressured.budget_scale(), 60_000);
        assert_eq!(24_i64 * 3_600_000 / pressured.interval_divisor(), 3_600_000);
    }
    use super::*;

    /// btrfs and an unlimited tmpfs report zero total and zero free inodes.
    /// That is no count at all, not a full filesystem, and must never refuse
    /// a gate or mark the sweep pressured.
    #[test]
    fn a_filesystem_without_an_inode_count_reports_unknown_inodes() {
        assert_eq!(
            headroom_from_counts(10, 0, 0),
            DiskHeadroom {
                bytes: 10,
                inodes: None
            }
        );
        assert_eq!(headroom_from_counts(10, 100, 0).inodes, Some(0));
        let unknown = headroom_from_counts(DEFAULT_GATE_HEADROOM_BYTES, 0, 0);
        assert!(
            refusal_with_headroom_and_gate_cache(
                Some(unknown.bytes),
                unknown.inodes,
                DEFAULT_GATE_HEADROOM_BYTES,
                MIN_GATE_HEADROOM_INODES,
                None,
            )
            .is_none()
        );
        assert_ne!(
            sweep_urgency_with_inodes(
                Some(unknown.bytes),
                DEFAULT_GATE_HEADROOM_BYTES,
                unknown.inodes,
                MIN_GATE_HEADROOM_INODES,
            ),
            SweepUrgency::Pressured
        );
    }

    #[test]
    fn low_inode_headroom_refuses_even_when_byte_headroom_is_ample() {
        let message = refusal_with_headroom(
            Some(DEFAULT_GATE_HEADROOM_BYTES),
            Some(MIN_GATE_HEADROOM_INODES - 1),
            DEFAULT_GATE_HEADROOM_BYTES,
            MIN_GATE_HEADROOM_INODES,
        )
        .expect("low inode headroom must refuse");
        assert!(
            message.contains("99999 inodes free, 100000 inodes required"),
            "{message}"
        );
    }

    #[test]
    fn inode_threshold_is_inclusive_and_unknown_inode_count_fails_open() {
        assert!(
            refusal_with_headroom(
                Some(DEFAULT_GATE_HEADROOM_BYTES),
                Some(MIN_GATE_HEADROOM_INODES),
                DEFAULT_GATE_HEADROOM_BYTES,
                MIN_GATE_HEADROOM_INODES,
            )
            .is_none()
        );
        assert!(
            refusal_with_headroom(
                Some(DEFAULT_GATE_HEADROOM_BYTES),
                None,
                DEFAULT_GATE_HEADROOM_BYTES,
                MIN_GATE_HEADROOM_INODES,
            )
            .is_none()
        );
    }

    #[test]
    fn inode_pressure_also_accelerates_the_artifact_sweep() {
        assert_eq!(
            sweep_urgency_with_inodes(
                Some(DEFAULT_GATE_HEADROOM_BYTES),
                DEFAULT_GATE_HEADROOM_BYTES,
                Some(MIN_GATE_HEADROOM_INODES - 1),
                MIN_GATE_HEADROOM_INODES,
            ),
            SweepUrgency::Pressured
        );
        assert_eq!(
            sweep_urgency_with_inodes(
                Some(DEFAULT_GATE_HEADROOM_BYTES),
                DEFAULT_GATE_HEADROOM_BYTES,
                Some(MIN_GATE_HEADROOM_INODES),
                MIN_GATE_HEADROOM_INODES,
            ),
            SweepUrgency::Routine
        );
    }

    #[test]
    fn directory_usage_counts_nodes_and_hardlinks_without_following_symlinks() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("tree");
        std::fs::create_dir_all(tree.join("nested")).unwrap();
        std::fs::write(tree.join("nested/file"), b"abc").unwrap();
        std::fs::hard_link(tree.join("nested/file"), tree.join("hardlink")).unwrap();
        let outside = root.path().join("outside");
        std::fs::write(&outside, b"outside").unwrap();
        symlink(&outside, tree.join("link")).unwrap();

        let usage = directory_usage_without_following_links(&tree).unwrap();
        assert_eq!(
            usage.bytes, 6,
            "both hard-linked paths retain their logical byte size; the symlink target is outside the tree"
        );
        assert_eq!(
            usage.inodes, 4,
            "the tree root, nested directory, file, and symlink each use an inode; a hard link does not"
        );
    }

    #[test]
    fn bounded_directory_usage_does_not_return_partial_counts() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), b"content").unwrap();
        assert!(
            directory_usage_bounded(
                root.path(),
                std::time::Instant::now() - std::time::Duration::from_millis(1),
            )
            .is_none()
        );
    }

    #[test]
    fn ample_space_does_not_refuse() {
        assert!(refusal(Some(50 * 1024 * 1024 * 1024), DEFAULT_GATE_HEADROOM_BYTES).is_none());
    }

    #[test]
    fn exactly_the_requirement_is_enough() {
        assert!(
            refusal(
                Some(DEFAULT_GATE_HEADROOM_BYTES),
                DEFAULT_GATE_HEADROOM_BYTES
            )
            .is_none()
        );
    }

    /// The observed failure: 1.4 GiB free, and the build died claiming
    /// unrelated test failures.
    #[test]
    fn too_little_space_refuses_and_says_so_in_bytes_a_human_reads() {
        let message = refusal(Some(1_503_238_553), DEFAULT_GATE_HEADROOM_BYTES)
            .expect("1.4 GiB must refuse against an 8 GiB requirement");
        assert!(message.contains("1.4 GiB free"), "{message}");
        assert!(message.contains("8.0 GiB required"), "{message}");
    }

    /// The point of the message is that the *next* failure is diagnosable, so
    /// it has to say what a disk failure looks like and how to recover.
    #[test]
    fn the_refusal_explains_the_symptom_and_names_a_recovery() {
        let message = refusal(Some(0), DEFAULT_GATE_HEADROOM_BYTES).unwrap();
        assert!(message.contains("cached"), "{message}");
        assert!(message.contains("Reclaim space"), "{message}");
    }

    /// The regression that made #167 worth filing: the recovery command has to
    /// survive being pasted into a shell.
    ///
    /// Asserted as a property rather than against the literal text, because
    /// the failure was not "the wrong command" -- it was a command whose
    /// meaning depended on a substitution that silently produced nothing.
    /// Any future edit that reintroduces one fails here regardless of which
    /// subcommand it names.
    #[test]
    fn the_recovery_command_does_not_depend_on_a_command_substitution() {
        let message = refusal(Some(0), DEFAULT_GATE_HEADROOM_BYTES).unwrap();
        assert!(
            !message.contains("$("),
            "a substitution that resolves to nothing turns the suggestion into a \
             different command, and the operator reading this has no disk to spare \
             for finding that out: {message}"
        );
        assert!(
            !message.contains("/*/"),
            "an unanchored glob is what the empty substitution expanded against: {message}"
        );
    }

    /// Refusing every gate because the syscall failed would be worse than the
    /// problem it prevents.
    #[test]
    fn unknown_free_space_does_not_refuse() {
        assert!(refusal(None, DEFAULT_GATE_HEADROOM_BYTES).is_none());
    }

    /// #295: the gate cache was the largest reclaimable item and the message
    /// never mentioned it. With a measured size it must say where and how much.
    ///
    /// And it must say what `gc plan` will actually do with it: the cache
    /// this gate reuses is kept (active), so a message promising it would be
    /// proposed sends the operator to a plan that proposes nothing.
    #[test]
    fn a_measured_gate_cache_is_named_with_its_bytes() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let root = std::path::Path::new("/cache/gates/abc");
        let usage = GateCacheUsage {
            root,
            total_bytes: 7 * GIB + 800 * 1024 * 1024,
            total_inodes: 19_000,
            active_key: "rust-workspace-v3",
            active_bytes: 5 * GIB,
            active_inodes: 11_000,
        };
        let message =
            refusal_with_gate_cache(Some(0), DEFAULT_GATE_HEADROOM_BYTES, Some(usage)).unwrap();
        assert!(message.contains("gate cache holds 7.8 GiB"), "{message}");
        assert!(message.contains("/cache/gates/abc"), "{message}");
        assert!(
            message.contains("5.0 GiB in rust-workspace-v3"),
            "{message}"
        );
        assert!(message.contains("keeps active"), "{message}");
        assert!(message.contains("2.8 GiB in older entries"), "{message}");
        assert!(message.contains("--include-active-gate-cache"), "{message}");
        assert!(message.contains("rebuilds it from scratch"), "{message}");
        assert!(!message.contains("least recently used"), "{message}");
        assert!(message.contains("aethyme broker gc plan"), "{message}");
        // An empty cache is not worth a sentence.
        let empty = GateCacheUsage {
            total_bytes: 0,
            total_inodes: 0,
            active_bytes: 0,
            active_inodes: 0,
            ..usage
        };
        let quiet =
            refusal_with_gate_cache(Some(0), DEFAULT_GATE_HEADROOM_BYTES, Some(empty)).unwrap();
        assert!(!quiet.contains("gate cache holds"), "{quiet}");
    }

    /// The simulated reading is for throwaway repositories only: a real
    /// checkout with a full disk must still be refused, whatever the
    /// environment says.
    #[test]
    fn simulated_free_space_applies_only_to_a_throwaway_repository() {
        let value = Some(std::ffi::OsStr::new("4096"));
        let throwaway = tempfile::tempdir().unwrap();
        assert_eq!(
            simulated_available_bytes_from(value, throwaway.path()),
            Some(4096)
        );

        let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(
            !crate::host_state::path_is_ephemeral(checkout),
            "this test needs a checkout outside the temporary directory"
        );
        assert_eq!(simulated_available_bytes_from(value, checkout), None);
    }

    #[test]
    fn simulated_free_inodes_apply_only_to_a_throwaway_repository() {
        let value = Some(std::ffi::OsStr::new("512"));
        let throwaway = tempfile::tempdir().unwrap();
        assert_eq!(
            simulated_available_inodes_from(value, throwaway.path()),
            Some(512)
        );

        let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(
            !crate::host_state::path_is_ephemeral(checkout),
            "this test needs a checkout outside the temporary directory"
        );
        assert_eq!(simulated_available_inodes_from(value, checkout), None);
    }

    #[test]
    fn an_unset_or_unparsable_simulation_reads_the_real_disk() {
        let throwaway = tempfile::tempdir().unwrap();
        assert_eq!(simulated_available_bytes_from(None, throwaway.path()), None);
        assert_eq!(
            simulated_available_bytes_from(Some(std::ffi::OsStr::new("lots")), throwaway.path()),
            None
        );
    }

    #[test]
    fn the_real_filesystem_reports_something_plausible() {
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let headroom = available_headroom(here).expect("statvfs works on the checkout");
        assert!(headroom.bytes > 0, "a writable checkout has free bytes");
        assert!(available_bytes(here).is_some());
        // Uncounted (btrfs, unlimited tmpfs) or some free inodes.
        assert!(headroom.inodes.is_none_or(|inodes| inodes > 0));
    }
}

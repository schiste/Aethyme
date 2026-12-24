//! Stable disposable checkouts for exact-tree verification.
//!
//! A slot is a checkout, and a checkout nested inside another checkout cannot
//! be isolated from ancestor-based discovery. Anything that walks upward for a
//! workspace manifest -- the ordinary idiom, and the one this repository's own
//! test helpers use -- resolves to the *enclosing* repository whenever the slot
//! is absent or incomplete, and then answers confidently with someone else's
//! tree instead of failing. Outside the repository the same walk terminates
//! with nothing, which is loud (#149).
//!
//! A slot follows the broker's already repository-scoped worktree root so a
//! checkout and the verification of its exact tree land on the same volume.
//! Host state remains the fallback for an unavailable configured root, and
//! system temporary storage is the fallback for unavailable host state. The
//! repository itself remains the last resort. Placement is planned without
//! creating paths; acquisition rechecks the selected volume before writing.

use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use crate::{BrokerError, BrokerOpError, GitRepo};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod acquire;
mod acquire_at;
mod acquire_planned;
mod acquire_pooled;
mod acquire_wait;
mod cleanup;
mod handoff;
mod handoff_counts;
mod handoff_wait;
mod headroom;
mod materialize;
mod placement;
mod placement_candidates;
mod placement_refusal;
mod placement_roots;
mod probe;
mod reservations;
mod slot;
mod slot_lock;
mod storage;
mod volumes;

pub(crate) use handoff::PooledSlotHandoff;
use headroom::repository_fallback_slot_placement;
use headroom::slot_headroom_refusal;
pub(crate) use placement::SlotPlacement;
pub(crate) use placement::default_worktree_root_plan;
pub(crate) use placement::plan_graph_snapshot_slot_placement_with_worktree_root_plan;
pub(crate) use placement::plan_slot_placement;
pub(crate) use placement::plan_slot_placement_with_worktree_root_plan;
use placement_candidates::plan_slot_placement_for_worktree_candidates_with;
#[cfg(test)]
#[cfg(test)]
use placement_refusal::plan_slot_placement_in;
use placement_refusal::refused_slot_placement;
use placement_refusal::root_plan_repository_refusal;
#[cfg(test)]
#[cfg(test)]
use placement_roots::plan_slot_placement_for_roots;
use placement_roots::plan_slot_placement_for_worktree_candidates;
use probe::SLOT_RESERVATION_SUFFIX;
use probe::SlotProbe;
pub(crate) use probe::SlotReservation;
use probe::slot_reservations_directory;
use reservations::live_slot_reservations_ahead;
pub(crate) use slot::ExactTreeVerificationSlot;
use slot::cleanup_path_identity;
pub(crate) use storage::ensure_graph_snapshot_storage_available;
pub(crate) use storage::ensure_slot_storage_available;
use storage::graph_snapshot_capacity_refusal;
#[cfg(test)]
use storage::graph_snapshot_headroom;
#[cfg(test)]
#[cfg(test)]
use volumes::path_is_inside;
pub(crate) use volumes::removable_volume_unavailable_reason;
#[cfg(test)]
use volumes::removable_volume_unavailable_reason_with_root;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_snapshot_admission_includes_copy_and_recovery_headroom() {
        let bytes = 1024 * 1024;
        let inodes = 12;
        let required_bytes = crate::DEFAULT_GATE_HEADROOM_BYTES + 256 * 1024 * 1024 + bytes * 3;
        let required_inodes = crate::disk_headroom::MIN_GATE_HEADROOM_INODES + 1024 + inodes * 3;
        let capacity = crate::disk_headroom::DiskHeadroom {
            bytes: required_bytes,
            inodes: Some(required_inodes),
        };
        assert!(graph_snapshot_headroom(Some(capacity), bytes, inodes).is_ok());
        assert_eq!(
            graph_snapshot_headroom(
                Some(crate::disk_headroom::DiskHeadroom {
                    bytes: required_bytes - 1,
                    ..capacity
                }),
                bytes,
                inodes
            )
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::StorageFull
        );
        assert_eq!(
            graph_snapshot_headroom(
                Some(crate::disk_headroom::DiskHeadroom {
                    inodes: Some(required_inodes - 1),
                    ..capacity
                }),
                bytes,
                inodes
            )
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::StorageFull
        );
        // Filesystems which do not count inodes still require byte capacity.
        assert!(
            graph_snapshot_headroom(
                Some(crate::disk_headroom::DiskHeadroom {
                    inodes: None,
                    ..capacity
                }),
                bytes,
                inodes
            )
            .is_ok()
        );
    }

    #[test]
    fn graph_snapshot_admission_refuses_unknown_capacity_and_overflow() {
        assert!(
            graph_snapshot_headroom(None, 1, 1)
                .unwrap_err()
                .to_string()
                .contains("cannot measure")
        );
        let capacity = Some(crate::disk_headroom::DiskHeadroom {
            bytes: u64::MAX,
            inodes: Some(u64::MAX),
        });
        assert!(
            graph_snapshot_headroom(capacity, u64::MAX, 0)
                .unwrap_err()
                .to_string()
                .contains("overflow")
        );
        assert!(
            graph_snapshot_headroom(capacity, 0, u64::MAX)
                .unwrap_err()
                .to_string()
                .contains("overflow")
        );
    }

    #[test]
    fn graph_snapshot_slot_acquires_the_preflighted_placement_without_replanning() {
        let fx = fixture();
        let placement = SlotPlacement {
            directory: fx.temp.join("preflighted-only").join("graph-integrity"),
            inside_repository: false,
            preferred: None,
            refusals: Vec::new(),
            blocking_refusal: None,
        };
        let expected = placement.directory.join("slot");
        let slot =
            ExactTreeVerificationSlot::acquire_at_planned_placement(&fx.main, placement).unwrap();
        assert_eq!(slot.path, expected);
        assert!(expected.parent().unwrap().join("slot.lock").is_file());
        assert!(!fx.main.join(".aethyme/run/graph-integrity").exists());
    }

    /// A checkout directory, and the two storage roots the placement consults.
    struct Fixture {
        _root: tempfile::TempDir,
        main: PathBuf,
        host: PathBuf,
        temp: PathBuf,
    }

    fn git(repository: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repository)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let main = root_path.join("repo");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("README.md"), "verification fixture\n").unwrap();
        git(&main, &["add", "README.md"]);
        git(&main, &["commit", "-qm", "verification fixture"]);
        Fixture {
            main,
            host: root_path.join("host"),
            temp: root_path.join("temp"),
            _root: root,
        }
    }

    fn fixture_worktree_root_plan(fixture: &Fixture, root: &Path) -> crate::WorktreeRootPlan {
        let repository = GitRepo::discover(&fixture.main).unwrap();
        let common_dir = repository.git_common_dir().unwrap();
        crate::broker::lifecycle::plan_worktree_root_for(
            &fixture.main,
            Some(&common_dir),
            Some(root),
        )
    }

    #[test]
    fn a_slot_is_placed_outside_the_repository_it_verifies() {
        let fx = fixture();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        assert!(
            !placement.inside_repository,
            "placed at {}",
            placement.directory.display()
        );
        assert!(
            !path_is_inside(&fx.main, &placement.directory),
            "{} is under {}",
            placement.directory.display(),
            fx.main.display()
        );
        assert!(placement.directory.starts_with(&fx.host));
        assert!(placement.directory.ends_with("merge-sim"));
        assert_eq!(placement.preferred, None);
        assert!(placement.refusals.is_empty(), "{:?}", placement.refusals);
        assert!(
            !placement.directory.exists(),
            "planning must not create {}",
            placement.directory.display()
        );
    }

    #[test]
    fn a_repository_without_durable_host_state_lands_in_the_temporary_root() {
        let fx = fixture();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", None, &fx.temp);
        assert!(!placement.inside_repository);
        assert!(placement.directory.starts_with(fx.temp.join("aethyme-run")));
        assert!(placement.directory.ends_with("merge-sim"));
    }

    #[test]
    fn a_host_state_directory_inside_the_repository_is_not_used() {
        let fx = fixture();
        let inside = fx.main.join(".host");
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&inside), &fx.temp);
        assert!(!placement.inside_repository);
        assert!(!placement.directory.starts_with(&inside));
        assert!(placement.directory.starts_with(fx.temp.join("aethyme-run")));
    }

    #[test]
    fn every_outside_location_being_unwritable_falls_back_into_the_repository() {
        let fx = fixture();
        // A file where a directory must go is the portable way to make a
        // location unwritable without changing process privileges.
        std::fs::write(&fx.host, "not a directory").unwrap();
        std::fs::write(&fx.temp, "not a directory").unwrap();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        assert!(placement.inside_repository);
        assert_eq!(
            placement.directory,
            fx.main
                .canonicalize()
                .unwrap()
                .join(".aethyme/run/merge-sim")
        );
        let preferred = placement.preferred.expect("the wanted location is named");
        assert!(preferred.starts_with(&fx.host), "{}", preferred.display());
        assert!(preferred.ends_with("merge-sim"));
        assert_eq!(placement.refusals.len(), 2, "{:?}", placement.refusals);
        assert!(
            placement
                .refusals
                .iter()
                .all(|refusal| refusal.contains("merge-sim")),
            "{:?}",
            placement.refusals
        );
    }

    #[test]
    fn a_writable_temporary_root_is_preferred_over_the_repository() {
        let fx = fixture();
        std::fs::write(&fx.host, "not a directory").unwrap();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        assert!(!placement.inside_repository);
        assert!(placement.directory.starts_with(fx.temp.join("aethyme-run")));
        assert_eq!(placement.refusals.len(), 1, "{:?}", placement.refusals);
    }

    #[test]
    fn a_missing_removable_mount_is_refused_without_creating_its_mountpoint() {
        let fx = fixture();
        let volumes = fx._root.path().join("volumes");
        std::fs::create_dir(&volumes).unwrap();
        let target = volumes.join("gone/worktrees/repo/.aethyme/run/merge-sim");

        let refusal = removable_volume_unavailable_reason_with_root(&target, &volumes)
            .expect("a missing mount must be refused");

        assert!(refusal.contains("is not mounted"), "{refusal}");
        assert!(!volumes.join("gone").exists());
    }

    #[test]
    fn a_worktree_root_slot_is_scoped_under_its_existing_repository_directory_once() {
        let fx = fixture();
        let worktree_root = fx._root.path().join("worktrees/repo-key");
        std::fs::create_dir_all(&worktree_root).unwrap();
        let resolved_worktree_root = std::fs::canonicalize(&worktree_root).unwrap();
        let placement = plan_slot_placement_for_roots(
            &fx.main,
            "merge-sim",
            Some(&worktree_root),
            None,
            &fx.temp,
            "repo-key",
        );

        assert_eq!(
            placement.directory,
            resolved_worktree_root.join(".aethyme/run/merge-sim")
        );
        assert!(
            !placement
                .directory
                .to_string_lossy()
                .contains("repo-key/repo-key"),
            "repository key was appended twice: {}",
            placement.directory.display()
        );
        assert!(!placement.directory.exists());
    }

    #[test]
    fn an_unavailable_explicit_worktree_root_does_not_fall_back_to_another_volume() {
        let fx = fixture();
        let unavailable_root = fx._root.path().join("not-a-directory");
        std::fs::write(&unavailable_root, "file blocks the root path").unwrap();
        let candidates = vec![(
            unavailable_root.clone(),
            crate::WorktreeRootSource::EnvironmentOverride,
        )];
        let placement = plan_slot_placement_for_worktree_candidates(
            &fx.main,
            "merge-sim",
            &candidates,
            &fx.temp,
            "repo-key",
            true,
        );
        let expected = unavailable_root.join(".aethyme/run/merge-sim");

        assert!(placement.blocking_refusal.is_some());
        assert_eq!(placement.preferred.as_deref(), Some(expected.as_path()));
        assert!(!expected.exists());
        assert!(
            !fx.temp.join("aethyme-run/repo-key/merge-sim").exists(),
            "an explicit root must not fall back to a different volume"
        );
        assert!(
            ExactTreeVerificationSlot::acquire_at(&fx.main, placement).is_err(),
            "an unavailable explicit root must fail before creating a slot"
        );
        assert!(!expected.exists());
    }

    #[test]
    fn a_library_worktree_root_places_slots_under_the_accepted_root() {
        let fx = fixture();
        let worktree_root = fx._root.path().join("library-worktrees");
        std::fs::create_dir_all(&worktree_root).unwrap();
        let resolved_worktree_root = std::fs::canonicalize(&worktree_root).unwrap();
        let root_plan = fixture_worktree_root_plan(&fx, &worktree_root);

        let placement =
            plan_slot_placement_with_worktree_root_plan(&fx.main, "merge-sim", &root_plan);

        assert_eq!(
            placement.directory,
            resolved_worktree_root.join(".aethyme/run/merge-sim")
        );
        assert_eq!(placement.preferred, None);
        assert!(!placement.inside_repository);
        assert!(!placement.directory.exists());
    }

    #[test]
    fn an_unavailable_library_worktree_root_is_strict_and_creates_no_fallback() {
        let fx = fixture();
        let unavailable_root = fx._root.path().join("not-a-directory");
        std::fs::write(&unavailable_root, "file blocks the root path").unwrap();
        let root_plan = fixture_worktree_root_plan(&fx, &unavailable_root);
        let expected = unavailable_root.join(".aethyme/run/merge-sim");

        let placement =
            plan_slot_placement_with_worktree_root_plan(&fx.main, "merge-sim", &root_plan);

        assert!(placement.blocking_refusal.is_some());
        assert_eq!(placement.preferred.as_deref(), Some(expected.as_path()));
        assert!(!expected.exists());
        assert!(
            ExactTreeVerificationSlot::acquire_with_worktree_root_plan(
                &fx.main,
                "merge-sim",
                &root_plan,
            )
            .is_err(),
            "an unavailable library override must fail before creating a slot"
        );
        assert!(!expected.exists());
        assert!(
            !fx.temp.join("aethyme-run/repo-key/merge-sim").exists(),
            "a library override must not fall back to temporary storage"
        );
    }

    #[test]
    fn a_strict_override_with_unresolved_parent_traversal_creates_no_slot_artifacts() {
        let fx = fixture();
        std::fs::create_dir_all(&fx.main).unwrap();
        let missing = fx._root.path().join("missing");
        // The unresolved traversal would end under the checkout if followed.
        let override_root = fx._root.path().join("missing/../repo/.aethyme/worktrees");
        let root_plan = fixture_worktree_root_plan(&fx, &override_root);

        let placement =
            plan_slot_placement_with_worktree_root_plan(&fx.main, "merge-sim", &root_plan);

        assert!(placement.blocking_refusal.is_some());
        assert!(
            placement
                .blocking_refusal
                .as_deref()
                .is_some_and(|reason| reason.contains("ambiguous path resolution")),
            "{:?}",
            placement.blocking_refusal
        );
        assert!(
            ExactTreeVerificationSlot::acquire_with_worktree_root_plan(
                &fx.main,
                "merge-sim",
                &root_plan,
            )
            .is_err()
        );
        assert!(!missing.exists());
        assert!(!fx.main.join(".aethyme").exists());
        assert!(!fx.temp.join("aethyme-run").exists());
    }

    #[test]
    fn a_strict_override_with_low_bytes_or_inodes_does_not_create_a_fallback() {
        let fx = fixture();
        let override_root = fx._root.path().join("library-worktrees");
        let candidates = vec![(
            override_root.clone(),
            crate::WorktreeRootSource::LibraryOverride,
        )];

        for reason in [
            "available bytes are below the gate reserve",
            "available inodes are below the gate reserve",
        ] {
            let placement = plan_slot_placement_for_worktree_candidates_with(
                &fx.main,
                "merge-sim",
                &candidates,
                &fx.temp,
                "repo-key",
                true,
                |_| None,
                |_| Some(reason.to_string()),
            );
            let expected = fx
                ._root
                .path()
                .canonicalize()
                .unwrap()
                .join("library-worktrees/.aethyme/run/merge-sim");

            assert!(placement.blocking_refusal.is_some(), "{reason}");
            assert!(placement.refusals[0].contains(reason));
            assert_eq!(placement.directory, expected);
            assert!(!expected.exists());
            assert!(ExactTreeVerificationSlot::acquire_at(&fx.main, placement).is_err());
            assert!(!expected.exists());
            assert!(
                !fx.temp.join("aethyme-run/repo-key/merge-sim").exists(),
                "a strict override must not fall back after {reason}"
            );
        }
    }

    #[test]
    fn graph_snapshot_capacity_can_select_a_later_non_strict_root() {
        let fx = fixture();
        let first_root = fx
            ._root
            .path()
            .canonicalize()
            .unwrap()
            .join("first-worktrees");
        let second_root = fx
            ._root
            .path()
            .canonicalize()
            .unwrap()
            .join("second-worktrees");
        let candidates = vec![
            (
                first_root.clone(),
                crate::WorktreeRootSource::RepositoryConfig,
            ),
            (second_root.clone(), crate::WorktreeRootSource::HostState),
        ];

        let placement = plan_slot_placement_for_worktree_candidates_with(
            &fx.main,
            "graph-integrity",
            &candidates,
            &fx.temp,
            "repo-key",
            false,
            |_| None,
            |directory| {
                directory
                    .starts_with(first_root.join(".aethyme/run/graph-integrity"))
                    .then(|| "insufficient capacity for exact graph snapshot".into())
            },
        );

        assert!(
            placement
                .directory
                .starts_with(second_root.join(".aethyme/run/graph-integrity")),
            "selected {} after refusing first root: {:?}",
            placement.directory.display(),
            placement.refusals
        );
        assert!(
            placement
                .refusals
                .iter()
                .any(|reason| reason.contains("insufficient capacity for exact graph snapshot")),
            "the rejected candidate should be recorded: {:?}",
            placement.refusals
        );
        assert!(
            !placement.directory.exists(),
            "planning must not create a slot"
        );
    }

    #[test]
    fn the_repository_fallback_refuses_low_headroom_without_creating_a_slot() {
        let fx = fixture();
        let preferred = fx
            ._root
            .path()
            .join("external/repo-key/.aethyme/run/merge-sim");
        let placement = repository_fallback_slot_placement(
            &fx.main,
            "merge-sim",
            Some(preferred),
            Vec::new(),
            |_| Some("available headroom is below the gate reserve".into()),
        );
        let expected = fx.main.join(".aethyme/run/merge-sim");

        assert!(placement.inside_repository);
        assert!(placement.blocking_refusal.is_some());
        assert_eq!(placement.directory, expected);
        assert!(!expected.exists());
        assert!(ExactTreeVerificationSlot::acquire_at(&fx.main, placement).is_err());
        assert!(!expected.exists());
    }

    #[test]
    fn two_namespaces_never_share_a_directory() {
        let fx = fixture();
        assert_ne!(
            plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp).directory,
            plan_slot_placement_in(&fx.main, "graph-integrity", Some(&fx.host), &fx.temp).directory
        );
    }

    /// A verification that finds slot 0 busy takes another slot instead of
    /// waiting: this is the whole throughput change. Run on a thread with a
    /// timeout so a regression to "block on one slot" fails rather than hangs.
    #[test]
    fn a_busy_slot_does_not_block_a_second_verification() {
        let fx = fixture();
        let first = ExactTreeVerificationSlot::acquire_pooled(&fx.main, "merge-sim", 2).unwrap();
        let main = fx.main.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let second = ExactTreeVerificationSlot::acquire_pooled(&main, "merge-sim", 2).unwrap();
            sender.send(second.path.clone()).unwrap();
        });
        let second = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a second verification waited for a busy slot while another was free");
        assert_ne!(first.path, second, "two verifications shared one checkout");
    }

    /// Paths are stable and bounded: releasing and re-acquiring lands on the
    /// same checkout, and slot 0 is the existing single-slot placement, so the
    /// directory installations already keep warm stays the one used first.
    #[test]
    fn pooled_slots_keep_stable_paths_and_slot_zero_is_the_existing_placement() {
        let fx = fixture();
        let first = ExactTreeVerificationSlot::acquire_pooled(&fx.main, "merge-sim", 4).unwrap();
        let path = first.path.clone();
        drop(first);
        let again = ExactTreeVerificationSlot::acquire_pooled(&fx.main, "merge-sim", 4).unwrap();
        assert_eq!(again.path, path, "a released slot was not reused");
        drop(again);
        let single = ExactTreeVerificationSlot::acquire(&fx.main, "merge-sim").unwrap();
        assert_eq!(
            single.path, path,
            "slot 0 moved away from the existing placement"
        );
    }

    /// With every slot busy a verification waits, and takes the slot as soon as
    /// it is released -- the pool bounds concurrency, it never fails a submit.
    #[test]
    fn a_full_pool_waits_for_a_released_slot() {
        let fx = fixture();
        let held = ExactTreeVerificationSlot::acquire_pooled(&fx.main, "merge-sim", 1).unwrap();
        let held_path = held.path.clone();
        let main = fx.main.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let slot = ExactTreeVerificationSlot::acquire_pooled(&main, "merge-sim", 1).unwrap();
            sender.send(slot.path.clone()).unwrap();
        });
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(600))
                .is_err(),
            "a verification entered a slot another one still holds"
        );
        drop(held);
        let path = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a released slot was never taken");
        assert_eq!(path, held_path);
    }

    /// A gate that already holds its host resources and is waiting for a slot
    /// again gets the next free one, ahead of a new submit: a free slot and a
    /// live reservation refuse the arrival, while the reserver itself takes
    /// the slot. Otherwise new arrivals could take every freed slot while the
    /// re-acquirer sits on an exclusive build cache. Checked on one pass of
    /// the pool, so the outcome never depends on two pollers' timing.
    #[test]
    fn a_live_reservation_keeps_a_free_slot_from_a_new_arrival() {
        let fx = fixture();
        let plan = default_worktree_root_plan(&fx.main);
        let placements = vec![plan_slot_placement_with_worktree_root_plan(
            &fx.main,
            "merge-sim",
            &plan,
        )];
        let directory = slot_reservations_directory(&fx.main, "merge-sim");

        // No reservation: an arrival takes the free slot.
        assert_eq!(live_slot_reservations_ahead(&directory, None), 0);
        let SlotProbe::Acquired(slot) =
            ExactTreeVerificationSlot::try_acquire_beyond(&fx.main, &placements, 0).unwrap()
        else {
            panic!("a free slot was refused with no reservation live");
        };
        drop(slot);

        let reservation = SlotReservation::create(&fx.main, "merge-sim").unwrap();
        let ahead = live_slot_reservations_ahead(&directory, None);
        assert_eq!(ahead, 1, "an arrival did not see the live reservation");
        assert!(
            matches!(
                ExactTreeVerificationSlot::try_acquire_beyond(&fx.main, &placements, ahead)
                    .unwrap(),
                SlotProbe::Deferred
            ),
            "a new arrival took the only free slot a live reservation is waiting for"
        );
        // The slot it counted was left free and untouched for the reserver.
        let mine = live_slot_reservations_ahead(&directory, Some(&reservation.name));
        assert_eq!(mine, 0, "a reservation deferred to itself");
        let SlotProbe::Acquired(slot) =
            ExactTreeVerificationSlot::try_acquire_beyond(&fx.main, &placements, mine).unwrap()
        else {
            panic!("the reserver could not take the slot left to it");
        };
        assert_eq!(slot.path(), placements[0].directory.join("slot"));
        assert!(matches!(
            ExactTreeVerificationSlot::try_acquire_beyond(&fx.main, &placements, ahead).unwrap(),
            SlotProbe::Busy
        ));
        // Through the pooled wait too: the arrival keeps waiting while the
        // reservation is live, even with the slot free.
        drop(slot);
        let refused = ExactTreeVerificationSlot::acquire_pooled_until(
            &fx.main,
            "merge-sim",
            1,
            &plan,
            Duration::MAX,
            &mut |waited, _| waited >= Duration::from_millis(300),
        )
        .unwrap();
        assert!(refused.is_none(), "a new arrival jumped a live reservation");
        drop(reservation);
        let admitted = ExactTreeVerificationSlot::acquire_pooled_until(
            &fx.main,
            "merge-sim",
            1,
            &plan,
            Duration::MAX,
            &mut |waited, _| waited >= Duration::from_secs(5),
        )
        .unwrap();
        assert!(
            admitted.is_some(),
            "the slot stayed closed after the reservation ended"
        );
    }

    /// A reservation whose holder is gone (its lock is free) is removed by the
    /// next reader and never holds a slot back; one still locked does.
    #[test]
    fn a_dead_reservation_is_reaped_and_a_live_one_defers_arrivals() {
        let fx = fixture();
        let directory = slot_reservations_directory(&fx.main, "merge-sim");
        std::fs::create_dir_all(&directory).unwrap();
        let dead = directory.join(format!(
            "{:039}-0000000001-0000000000{SLOT_RESERVATION_SUFFIX}",
            1
        ));
        std::fs::write(&dead, "").unwrap();
        assert_eq!(live_slot_reservations_ahead(&directory, None), 0);
        assert!(
            !dead.exists(),
            "a reservation nobody holds was left in place"
        );

        let live = SlotReservation::create(&fx.main, "merge-sim").unwrap();
        assert_eq!(live_slot_reservations_ahead(&directory, None), 1);
        // A reservation never defers to itself or to later ones.
        assert_eq!(
            live_slot_reservations_ahead(&directory, Some(&live.name)),
            0
        );
        let later = SlotReservation::create(&fx.main, "merge-sim").unwrap();
        assert_eq!(
            live_slot_reservations_ahead(&directory, Some(&later.name)),
            1
        );
        let plan = default_worktree_root_plan(&fx.main);
        let deferred = ExactTreeVerificationSlot::acquire_pooled_until(
            &fx.main,
            "merge-sim",
            2,
            &plan,
            Duration::MAX,
            &mut |waited, _| waited >= Duration::from_millis(500),
        )
        .unwrap();
        assert!(
            deferred.is_none(),
            "a new arrival took one of two free slots both live reservations need"
        );
        drop(later);
        let admitted = ExactTreeVerificationSlot::acquire_pooled_until(
            &fx.main,
            "merge-sim",
            2,
            &plan,
            Duration::MAX,
            &mut |waited, _| waited >= Duration::from_secs(5),
        )
        .unwrap();
        assert!(
            admitted.is_some(),
            "the slot beyond the live reservation stayed closed"
        );
        let path = live.path.clone();
        drop(live);
        assert!(!path.exists(), "a dropped reservation left its file behind");
    }

    /// A free slot is taken without a word; a full pool says so at once and
    /// again on every report interval, so a queued submit never looks hung.
    #[test]
    fn a_waiting_verification_reports_at_once_and_then_on_every_interval() {
        let fx = fixture();
        let free_waits = std::cell::Cell::new(0);
        drop(
            ExactTreeVerificationSlot::acquire_pooled_reporting(
                &fx.main,
                "merge-sim",
                1,
                Duration::from_millis(100),
                &mut |_| free_waits.set(free_waits.get() + 1),
            )
            .unwrap(),
        );
        assert_eq!(free_waits.get(), 0, "a free slot reported a wait");

        let held = ExactTreeVerificationSlot::acquire_pooled(&fx.main, "merge-sim", 1).unwrap();
        let main = fx.main.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            ExactTreeVerificationSlot::acquire_pooled_reporting(
                &main,
                "merge-sim",
                1,
                Duration::from_millis(100),
                &mut |waited| sender.send(waited).unwrap(),
            )
            .unwrap()
        });
        let first = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("a blocked verification said nothing");
        assert!(
            first < Duration::from_millis(100),
            "the first report waited {first:?}"
        );
        let later = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("no report on the next interval");
        assert!(later >= Duration::from_millis(100), "{later:?}");
        drop(held);
        waiter.join().unwrap();
    }

    #[test]
    fn slot_reuses_one_path_and_removes_stale_contents() {
        let fx = fixture();
        let plan = || plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        let mut first = ExactTreeVerificationSlot::acquire_at(&fx.main, plan()).unwrap();
        let expected = first.path.clone();
        assert!(!path_is_inside(&fx.main, &expected));
        std::fs::create_dir_all(&first.path).unwrap();
        std::fs::write(first.path.join("stale"), "old run").unwrap();
        first.cleanup();
        assert!(!expected.exists());
        drop(first);

        let second = ExactTreeVerificationSlot::acquire_at(&fx.main, plan()).unwrap();
        assert_eq!(second.path, expected);
    }

    #[test]
    fn slot_cleanup_preserves_a_git_refusal_and_blocks_materialization() {
        let fx = fixture();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        let mut slot = ExactTreeVerificationSlot::acquire_at(&fx.main, placement).unwrap();
        let repository = GitRepo::discover(&fx.main).unwrap();
        let commit = repository.head_commit().unwrap();
        slot.materialize(&repository, &commit).unwrap();
        let sentinel = slot.path.join("retained-output");
        std::fs::write(&sentinel, "must remain").unwrap();
        let path = slot.path.to_str().unwrap().to_owned();
        git(
            &fx.main,
            &["worktree", "lock", "--reason", "keep for inspection", &path],
        );
        assert!(slot.cleanup_checked().is_err());
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "must remain");
        assert!(slot.materialize(&repository, &commit).is_err());
        let mut add_dispatched = false;
        assert!(
            slot.materialize_using(&commit, |_, _| {
                add_dispatched = true;
                GitRepo::discover(&fx.main)
            })
            .is_err()
        );
        assert!(
            !add_dispatched,
            "cleanup refusal must stop before dispatching worktree creation"
        );
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "must remain");
        assert!(
            repository
                .worktree_inventory()
                .unwrap()
                .iter()
                .any(|entry| entry.path == slot.path && entry.locked)
        );
        git(&fx.main, &["worktree", "unlock", &path]);
        slot.cleanup_checked().unwrap();
        assert!(!slot.path.exists());
    }

    #[test]
    fn slot_cleanup_reports_an_unexpected_file_without_removing_it() {
        let fx = fixture();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        let mut slot = ExactTreeVerificationSlot::acquire_at(&fx.main, placement).unwrap();
        std::fs::write(&slot.path, "preserve unexpected data").unwrap();
        let error = slot.cleanup_checked().unwrap_err();
        assert!(error.to_string().contains("retained for inspection"));
        assert_eq!(
            std::fs::read_to_string(&slot.path).unwrap(),
            "preserve unexpected data"
        );
        std::fs::remove_file(&slot.path).unwrap();
        slot.cleanup_checked().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn slot_cleanup_does_not_follow_a_replacement_symlink() {
        let fx = fixture();
        let placement = plan_slot_placement_in(&fx.main, "merge-sim", Some(&fx.host), &fx.temp);
        let mut slot = ExactTreeVerificationSlot::acquire_at(&fx.main, placement).unwrap();
        let other = fx._root.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("source"), "preserve source").unwrap();
        std::os::unix::fs::symlink(&other, &slot.path).unwrap();
        assert!(slot.cleanup_checked().is_err());
        assert!(
            slot.path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(other.join("source")).unwrap(),
            "preserve source"
        );
        std::fs::remove_file(&slot.path).unwrap();
    }
}

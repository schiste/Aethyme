//! `gc` over this repository's managed gate cache (#295).
//!
//! Gates keep their cargo target under the per-user cache directory, at
//! `<host cache>/gates/<repository key>/<managed_cache.key>`, not beside any
//! worktree. Every byte total `gc plan` produced was rooted somewhere else, so
//! on the host behind #295 it reported `0 build caches, 209.3 KiB reclaimable`
//! while 7.7 GiB sat here -- on a machine whose gates were refusing to start
//! for want of 8 GiB, and whose refusal message pointed at `gc plan`.
//!
//! Three rules decide what may be proposed, and apply re-proves the first two
//! at the moment of removal:
//!
//! 1. **Only this repository.** Another repository's subdirectory belongs to
//!    that repository's broker, which alone can see its gates.
//! 2. **Never while a gate may be using it.** A running gate holds the host
//!    resource lease named by [`crate::gates::managed_cache_lease_name`];
//!    every run also holds owner locks and, for sessions, a pidfile. Any of
//!    those -- or an unreadable registry -- holds the entry. On 2026-09-26 a
//!    blanket delete that skipped this broke a live gate in another repository.
//! 3. **Least recently used first, down to a budget.** A warm cache is what
//!    makes gates fast; the plan keeps the most recently used entries that fit
//!    `gate_cache_bytes_budget` and proposes the rest, rather than everything.

use crate::gates::confirmed_absent_until;
use crate::gc::{TreeRemoval, remove_condemned_tree};
use crate::{
    GcGateCacheCandidate, GcGateCacheDisposition, GcGateCacheEntry, GcGateCacheInventory, GitRepo,
};
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

mod expiration_verdict;
mod inspection;
mod last_use;
#[cfg(test)]
mod last_use_tests;
mod lease_checks;
mod location;
mod reclaim_removal;

use expiration_verdict::inspect_with_expiration;
use inspection::InspectParameters;
pub(crate) use inspection::{AgeReference, KeepRule, inspect, inspect_until};
pub(crate) use last_use::cache_kind;
use last_use::{days_between, last_used_at_ms, last_used_at_ms_until};
use lease_checks::{cache_leases, cache_leases_until, require_registry};
pub(crate) use location::{GateCacheLocation, location_in, retired_rotation};
use location::{cache_directory_status, is_real_directory};
pub(crate) use reclaim_removal::{GateCacheReclaim, reclaim_in};

const HEALTH_GATE_CACHE_ENTRY_BUDGET: usize = 16_384;

const MILLIS_PER_DAY: i64 = 86_400_000;

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository runtime directory, a gate cache root holding one entry of
    /// `bytes`, and a private host resource registry -- no environment.
    struct Fixture {
        _tmp: tempfile::TempDir,
        main_root: PathBuf,
        location: GateCacheLocation,
    }

    fn fixture(entry: &str, bytes: usize) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let main_root = tmp.path().join("repo");
        std::fs::create_dir_all(main_root.join(".aethyme/run/gates/owners")).unwrap();
        let root = tmp.path().join("cache/gates/rk");
        std::fs::create_dir_all(root.join(entry).join("debug")).unwrap();
        std::fs::write(root.join(entry).join("debug/blob"), vec![b'x'; bytes]).unwrap();
        let registry = tmp.path().join("state/host-resources.db");
        // Gates create the registry before any cache entry exists.
        crate::HostResourceCoordinator::open(&registry).unwrap();
        let location = GateCacheLocation {
            root,
            repository_key: "rk".into(),
            registry: Some(registry),
        };
        Fixture {
            _tmp: tmp,
            main_root,
            location,
        }
    }

    fn candidate(fixture: &Fixture, entry: &str) -> GcGateCacheCandidate {
        let usage = crate::disk_headroom::directory_usage_without_following_links(
            &fixture.location.root.join(entry),
        )
        .expect("fixture cache can be measured");
        GcGateCacheCandidate {
            entry: entry.into(),
            cache_key: retired_rotation(entry).map_or(entry, |(key, _)| key).into(),
            path: fixture
                .location
                .root
                .join(entry)
                .to_string_lossy()
                .into_owned(),
            // What a plan measured a moment ago.
            estimated_bytes: usage.bytes,
            estimated_inodes: Some(usage.inodes),
            last_used_at_ms: last_used_at_ms(&fixture.location.root.join(entry)).unwrap_or(0),
            age_days: 0,
            reason: String::new(),
        }
    }

    fn inspect_fixture(
        fixture: &Fixture,
        configured: &[&str],
    ) -> (GcGateCacheInventory, Vec<GcGateCacheCandidate>) {
        let mut records = crate::measurement::SizeRecords::default();
        let evaluated_at = crate::clock::epoch_ms();
        inspect(
            &fixture.main_root,
            &fixture.location,
            KeepRule {
                budget_bytes: 0,
                include_active: false,
                configured_keys: &configured.iter().map(|key| key.to_string()).collect(),
            },
            AgeReference {
                evaluated_at,
                age_anchor_ms: evaluated_at.div_euclid(MILLIS_PER_DAY) * MILLIS_PER_DAY,
            },
            crate::SizeScan::Measure,
            &mut records,
        )
    }

    fn set_tree_modified_at(path: &Path, modified: std::time::SystemTime) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let child = entry.path();
            if entry.file_type().unwrap().is_dir() {
                set_tree_modified_at(&child, modified);
            }
            std::fs::File::open(child)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }
        std::fs::File::open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    #[test]
    fn gate_cache_candidate_age_uses_the_gc_day_anchor() {
        let fixture = fixture("rust-workspace-v3", 10);
        let day_start = 100 * MILLIS_PER_DAY;
        let last_used_at = day_start - 60 * 60 * 1000;
        set_tree_modified_at(
            &fixture.location.root.join("rust-workspace-v3"),
            UNIX_EPOCH + std::time::Duration::from_millis(last_used_at as u64),
        );

        let evaluate = |evaluated_at| {
            let mut records = crate::measurement::SizeRecords::default();
            inspect(
                &fixture.main_root,
                &fixture.location,
                KeepRule {
                    budget_bytes: 0,
                    include_active: true,
                    configured_keys: &std::collections::BTreeSet::new(),
                },
                AgeReference {
                    evaluated_at,
                    age_anchor_ms: day_start,
                },
                crate::SizeScan::Measure,
                &mut records,
            )
            .1
        };

        let early_evaluation = day_start + 60 * 60 * 1000;
        let late_evaluation = day_start + 23 * 60 * 60 * 1000;
        assert_ne!(
            days_between(early_evaluation, last_used_at),
            days_between(late_evaluation, last_used_at),
            "exact evaluation time crosses a displayed age-day boundary"
        );

        let early = evaluate(early_evaluation);
        let late = evaluate(late_evaluation);
        assert_eq!(early, late);
        assert_eq!(early[0].age_days, 0);
        assert!(early[0].reason.contains("used 0 day(s) ago"));
    }

    #[test]
    fn gate_cache_health_inventory_discards_results_after_deadline() {
        let fixture = fixture("rust-workspace-v3", 10);
        let mut records = crate::measurement::SizeRecords::default();
        let evaluated_at = crate::clock::epoch_ms();
        let (inventory, candidates, complete) = inspect_until(
            &fixture.main_root,
            &fixture.location,
            KeepRule {
                budget_bytes: 0,
                include_active: false,
                configured_keys: &std::collections::BTreeSet::new(),
            },
            AgeReference {
                evaluated_at,
                age_anchor_ms: evaluated_at.div_euclid(MILLIS_PER_DAY) * MILLIS_PER_DAY,
            },
            crate::SizeScan::Recorded,
            &mut records,
            Instant::now() - std::time::Duration::from_millis(1),
        );

        assert!(!complete);
        assert!(inventory.is_none());
        assert!(candidates.is_empty());
    }

    #[test]
    fn bounded_gate_cache_inventory_accepts_a_confirmed_absent_root() {
        let fixture = fixture("rust-workspace-v3", 10);
        std::fs::remove_dir_all(&fixture.location.root).unwrap();
        let mut records = crate::measurement::SizeRecords::default();
        let evaluated_at = crate::clock::epoch_ms();
        let (inventory, candidates, complete) = inspect_until(
            &fixture.main_root,
            &fixture.location,
            KeepRule {
                budget_bytes: 0,
                include_active: false,
                configured_keys: &std::collections::BTreeSet::new(),
            },
            AgeReference {
                evaluated_at,
                age_anchor_ms: evaluated_at.div_euclid(MILLIS_PER_DAY) * MILLIS_PER_DAY,
            },
            crate::SizeScan::Recorded,
            &mut records,
            Instant::now() + std::time::Duration::from_secs(1),
        );

        assert!(complete);
        assert!(candidates.is_empty());
        let inventory = inventory.expect("confirmed absence is a complete empty inventory");
        assert!(inventory.entries.is_empty());
        assert_eq!(inventory.total_bytes, 0);
    }

    #[test]
    fn last_used_scan_stops_when_deadline_expires_mid_directory() {
        let fixture = fixture("rust-workspace-v3", 10);
        let path = fixture.location.root.join("rust-workspace-v3");
        let mut checks = 0;
        let result = last_used_at_ms_until(&path, &mut || {
            checks += 1;
            checks >= 4
        });

        assert_eq!(result, Err(()));
        assert_eq!(checks, 4, "the scan checks its bound between entries");
    }

    #[test]
    fn last_used_scan_fails_closed_on_enumeration_errors_but_accepts_absence() {
        let tmp = tempfile::tempdir().unwrap();
        let not_a_directory = tmp.path().join("cache-entry");
        std::fs::write(&not_a_directory, b"not a directory").unwrap();
        assert_eq!(
            last_used_at_ms_until(&not_a_directory, &mut || false),
            Err(()),
            "a partial mtime inventory must not rank a cache as stale"
        );

        assert_eq!(
            last_used_at_ms_until(&tmp.path().join("absent"), &mut || false),
            Ok(None),
            "a positively absent cache path has no inventory"
        );
    }

    #[test]
    fn bounded_cache_directory_probe_defers_on_metadata_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join("cache");
        let file = tmp.path().join("not-a-cache");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(&file, b"file").unwrap();

        assert_eq!(
            cache_directory_status(std::fs::symlink_metadata(&directory), true),
            Ok(true)
        );
        assert_eq!(
            cache_directory_status(std::fs::symlink_metadata(&file), true),
            Ok(false)
        );
        assert_eq!(
            cache_directory_status(
                Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                true
            ),
            Ok(false)
        );
        assert_eq!(
            cache_directory_status(
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
                true
            ),
            Err(())
        );
        assert_eq!(
            cache_directory_status(
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
                false
            ),
            Ok(false),
            "the unbounded planner keeps its prior best-effort behavior"
        );
    }

    /// Finding 1: an absent registry is a registry this process cannot see,
    /// not proof that no gate holds anything. Every entry is held with the
    /// path named, and apply neither removes the entry nor creates a
    /// registry as a side effect.
    #[test]
    fn an_absent_registry_holds_every_entry_and_apply_creates_none() {
        let mut fixture = fixture("rust-workspace-v2", 10);
        std::fs::create_dir_all(fixture.location.root.join("rust-workspace-v3")).unwrap();
        let absent = fixture.location.root.join("elsewhere/host-resources.db");
        fixture.location.registry = Some(absent.clone());
        let (inventory, candidates) = inspect_fixture(&fixture, &[]);
        assert!(candidates.is_empty(), "{candidates:?}");
        assert!(inventory.total_inodes.unwrap() > 0, "{inventory:#?}");
        assert!(inventory.held_inodes.unwrap() > 0, "{inventory:#?}");
        assert!(
            inventory
                .entries
                .iter()
                .all(|entry| entry.disposition == GcGateCacheDisposition::Held),
            "{inventory:#?}"
        );
        assert!(
            inventory.holders.iter().any(|holder| holder
                .contains(&format!("lease registry not found at {}", absent.display()))),
            "{:?}",
            inventory.holders
        );
        let error = reclaim_in(
            &fixture.main_root,
            &fixture.location,
            &candidate(&fixture, "rust-workspace-v2"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("lease registry not found"), "{error}");
        assert!(!absent.exists(), "apply must not create a registry");
        assert!(
            fixture
                .location
                .root
                .join("rust-workspace-v2/debug/blob")
                .is_file()
        );
    }

    /// Finding 2: an entry that changed after the plan -- a gate ran in it,
    /// so its size or last use moved -- is not the entry that was reviewed.
    #[test]
    fn apply_leaves_an_entry_that_changed_since_the_plan() {
        let grown = fixture("rust-workspace-v2", 1000);
        let reviewed = candidate(&grown, "rust-workspace-v2");
        std::fs::write(
            grown.location.root.join("rust-workspace-v2/debug/more"),
            vec![b'y'; 10],
        )
        .unwrap();
        let error = reclaim_in(&grown.main_root, &grown.location, &reviewed, None).unwrap_err();
        assert!(error.contains("changed since the plan"), "{error}");
        assert!(
            grown
                .location
                .root
                .join("rust-workspace-v2/debug/more")
                .is_file()
        );

        // Same bytes, one more empty directory: inode drift is a changed
        // entry even though the byte estimate stayed identical.
        let inode_changed = fixture("rust-workspace-v2", 1000);
        let reviewed = candidate(&inode_changed, "rust-workspace-v2");
        let cache_entry = inode_changed.location.root.join("rust-workspace-v2");
        let debug = cache_entry.join("debug");
        let empty = debug.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let unchanged_mtime =
            UNIX_EPOCH + std::time::Duration::from_millis(reviewed.last_used_at_ms as u64);
        std::fs::File::open(&empty)
            .unwrap()
            .set_modified(unchanged_mtime)
            .unwrap();
        std::fs::File::open(&debug)
            .unwrap()
            .set_modified(unchanged_mtime)
            .unwrap();
        std::fs::File::open(&cache_entry)
            .unwrap()
            .set_modified(unchanged_mtime)
            .unwrap();
        let after =
            crate::disk_headroom::directory_usage_without_following_links(&cache_entry).unwrap();
        assert_eq!(after.bytes, reviewed.estimated_bytes);
        assert_eq!(after.inodes, reviewed.estimated_inodes.unwrap() + 1);
        assert_eq!(
            last_used_at_ms(&cache_entry),
            Some(reviewed.last_used_at_ms),
            "the reviewed use time is unchanged too"
        );
        let error = reclaim_in(
            &inode_changed.main_root,
            &inode_changed.location,
            &reviewed,
            None,
        )
        .unwrap_err();
        assert!(error.contains("changed since the plan"), "{error}");
        assert!(
            inode_changed
                .location
                .root
                .join("rust-workspace-v2/debug/empty")
                .is_dir()
        );

        // Same size and inode count, later use: still not the reviewed entry.
        let used = fixture("rust-workspace-v2", 1000);
        let mut reviewed = candidate(&used, "rust-workspace-v2");
        reviewed.last_used_at_ms -= 60_000;
        let error = reclaim_in(&used.main_root, &used.location, &reviewed, None).unwrap_err();
        assert!(error.contains("changed since the plan"), "{error}");
        assert!(
            used.location
                .root
                .join("rust-workspace-v2/debug/blob")
                .is_file()
        );
    }

    /// Finding 3: the configured key is the active cache of its kind, even
    /// when an older generation carries the newer modification time.
    #[test]
    fn the_configured_key_is_active_whatever_the_mtimes_say() {
        let fixture = fixture("rust-workspace-v3", 10);
        let old = fixture.location.root.join("rust-workspace-v3");
        std::fs::File::open(old.join("debug/blob"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(86_400))
            .unwrap();
        std::fs::File::open(old.join("debug"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(86_400))
            .unwrap();
        std::fs::File::open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(86_400))
            .unwrap();
        // An older generation touched just now.
        std::fs::create_dir_all(fixture.location.root.join("rust-workspace-v2/debug")).unwrap();
        std::fs::write(
            fixture.location.root.join("rust-workspace-v2/debug/link"),
            "x",
        )
        .unwrap();

        let (inventory, _) = inspect_fixture(&fixture, &["rust-workspace-v3"]);
        let disposition = |name: &str| {
            inventory
                .entries
                .iter()
                .find(|entry| entry.entry == name)
                .unwrap()
                .disposition
        };
        assert_eq!(
            disposition("rust-workspace-v3"),
            GcGateCacheDisposition::Active
        );
        assert_eq!(
            disposition("rust-workspace-v2"),
            GcGateCacheDisposition::Reclaimable
        );

        // With no configuration the fallback is most recent use.
        let (inventory, _) = inspect_fixture(&fixture, &[]);
        assert_eq!(
            inventory
                .entries
                .iter()
                .find(|entry| entry.entry == "rust-workspace-v2")
                .unwrap()
                .disposition,
            GcGateCacheDisposition::Active
        );
    }

    fn hold_lease(fixture: &Fixture, cache_key: &str) -> crate::HostResourceCoordinator {
        let mut coordinator =
            crate::HostResourceCoordinator::open(fixture.location.registry.as_deref().unwrap())
                .unwrap();
        coordinator
            .acquire(&crate::HostResourceRequest {
                schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: "a-running-gate".into(),
                repository: "rk".into(),
                worktree_fingerprint: "wt".into(),
                run_id: "gate".into(),
                ttl_seconds: 600,
                holder_pid: Some(std::process::id()),
                resources: vec![crate::HostResourceRequirement {
                    key: "managed_cache".into(),
                    resource: crate::HostResourceKind::ExclusiveKey {
                        name: crate::gates::managed_cache_lease_name("rk", cache_key),
                    },
                }],
            })
            .unwrap();
        coordinator
    }

    /// (a) at apply time: the plan may be minutes old, and a gate that took
    /// the entry's lease since must win. The entry is left exactly in place.
    #[test]
    fn apply_leaves_an_entry_whose_lease_a_gate_now_holds() {
        let fixture = fixture("rust-workspace-v3", 1000);
        let _gate = hold_lease(&fixture, "rust-workspace-v3");
        let error = reclaim_in(
            &fixture.main_root,
            &fixture.location,
            &candidate(&fixture, "rust-workspace-v3"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("a gate holds this cache"), "{error}");
        assert!(
            fixture
                .location
                .root
                .join("rust-workspace-v3/debug/blob")
                .is_file()
        );
    }

    /// (a) at apply time, for the witnesses that are not leases: a held owner
    /// lock or a live pidfile means a gate of this repository is running.
    #[test]
    fn apply_leaves_every_entry_while_a_gate_owner_lock_or_pidfile_is_live() {
        let fixture = fixture("rust-workspace-v3", 1000);
        let run_dir = fixture.main_root.join(".aethyme/run/gates");

        let lock = std::fs::File::create(run_dir.join("owners/rust-all-0.lock")).unwrap();
        lock.lock().unwrap();
        let error = reclaim_in(
            &fixture.main_root,
            &fixture.location,
            &candidate(&fixture, "rust-workspace-v3"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("owner lock"), "{error}");
        lock.unlock().unwrap();

        let pid = std::process::id();
        std::fs::write(run_dir.join("7-rust.pid"), format!("{pid} tree {pid} -")).unwrap();
        let error = reclaim_in(
            &fixture.main_root,
            &fixture.location,
            &candidate(&fixture, "rust-workspace-v3"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("pidfile"), "{error}");
        assert!(
            fixture
                .location
                .root
                .join("rust-workspace-v3/debug/blob")
                .is_file()
        );

        // The lease gc took to decide was released on every refusal.
        let coordinator =
            crate::HostResourceCoordinator::open(fixture.location.registry.as_deref().unwrap())
                .unwrap();
        assert!(coordinator.list(false).unwrap().is_empty());
    }

    /// (f) at apply time: the bytes reported are the bytes that were on disk
    /// immediately before removal, nothing is left renamed aside, and the
    /// lease is released for the next gate.
    #[test]
    fn apply_removes_an_idle_entry_and_reports_its_bytes() {
        let fixture = fixture("rust-workspace-v3", 1234);
        let outcome = reclaim_in(
            &fixture.main_root,
            &fixture.location,
            &candidate(&fixture, "rust-workspace-v3"),
            None,
        )
        .unwrap();
        assert_eq!(outcome, GateCacheReclaim::Removed(1234));
        assert_eq!(
            std::fs::read_dir(&fixture.location.root).unwrap().count(),
            0,
            "neither the entry nor a renamed-aside copy may remain"
        );
        let coordinator =
            crate::HostResourceCoordinator::open(fixture.location.registry.as_deref().unwrap())
                .unwrap();
        assert!(coordinator.list(false).unwrap().is_empty());
    }

    /// (b) at apply time: a journal naming a path outside this repository's
    /// root is refused, even when the entry name matches.
    #[test]
    fn apply_refuses_a_path_outside_this_repository_cache() {
        let fixture = fixture("rust-workspace-v3", 10);
        let other = fixture
            .location
            .root
            .parent()
            .unwrap()
            .join("other-repo/rust-workspace-v3");
        std::fs::create_dir_all(&other).unwrap();
        let mut foreign = candidate(&fixture, "rust-workspace-v3");
        foreign.path = other.to_string_lossy().into_owned();
        let error = reclaim_in(&fixture.main_root, &fixture.location, &foreign, None).unwrap_err();
        assert!(
            error.contains("is not an entry of this repository"),
            "{error}"
        );
        assert!(other.is_dir());
        let mut escaping = candidate(&fixture, "../other-repo/rust-workspace-v3");
        escaping.path = other.to_string_lossy().into_owned();
        assert!(reclaim_in(&fixture.main_root, &fixture.location, &escaping, None).is_err());
        assert!(other.is_dir());
    }

    /// An unreadable registry is not evidence that no gate runs.
    #[test]
    fn an_unlocatable_registry_holds_every_entry() {
        let mut fixture = fixture("rust-workspace-v3", 10);
        fixture.location.registry = None;
        let mut records = crate::measurement::SizeRecords::default();
        let evaluated_at = crate::clock::epoch_ms();
        let (inventory, candidates) = inspect(
            &fixture.main_root,
            &fixture.location,
            KeepRule {
                budget_bytes: 0,
                include_active: false,
                configured_keys: &Default::default(),
            },
            AgeReference {
                evaluated_at,
                age_anchor_ms: evaluated_at.div_euclid(MILLIS_PER_DAY) * MILLIS_PER_DAY,
            },
            crate::SizeScan::Measure,
            &mut records,
        );
        assert!(candidates.is_empty(), "{candidates:?}");
        assert_eq!(
            inventory.entries[0].disposition,
            GcGateCacheDisposition::Held
        );
        assert!(
            reclaim_in(
                &fixture.main_root,
                &fixture.location,
                &candidate(&fixture, "rust-workspace-v3"),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn a_cache_kind_drops_only_a_trailing_version() {
        assert_eq!(cache_kind("rust-workspace-v3"), "rust-workspace");
        assert_eq!(cache_kind("rust-workspace-v12"), "rust-workspace");
        assert_eq!(cache_kind("rust-workspacev2"), "rust-workspace");
        assert_eq!(cache_kind("py-tools"), "py-tools");
        assert_eq!(cache_kind("node-18"), "node-18");
        assert_eq!(cache_kind("v3"), "v3");
    }

    #[test]
    fn a_retired_rotation_name_yields_its_key_and_pid() {
        assert_eq!(
            retired_rotation(".rust-workspace-v3.retired-1700000000000-4242"),
            Some(("rust-workspace-v3", 4242))
        );
        assert_eq!(retired_rotation("rust-workspace-v3"), None);
        assert_eq!(retired_rotation(".rust.retired-x-1"), None);
        assert_eq!(retired_rotation(".retired-1-2"), None);
        assert_eq!(retired_rotation(".k.retired-1-notapid"), None);
    }
}

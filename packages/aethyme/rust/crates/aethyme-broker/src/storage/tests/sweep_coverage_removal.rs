//! What one preparation-cache sweep refuses to remove, and what it keeps when
//! a lease, the journal or the cache itself cannot be trusted.

use super::*;
use crate::preparation::rotation_debt::{self, DirectoryIdentity, RotationDebt};
use crate::preparation::rotation_journal;
use std::os::unix::fs::{PermissionsExt, symlink};

const R: &str = TEST_PREPARATION_REPOSITORY;
const OTHER: &str = concat!(
    "bbbbbbbbbbbbbbbb",
    "bbbbbbbbbbbbbbbb",
    "bbbbbbbbbbbbbbbb",
    "bbbbbbbbbbbbbbbb"
);
const DEAD: &str = "cccccccccccc";
const RETIRED_SUFFIX: &str = ".retired-1700000000000-42";

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cache: PathBuf,
    db: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cache = root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(root.join("main")).unwrap();
    let db = test_host_resource_db(&root);
    Fixture {
        _tmp: tmp,
        root,
        cache,
        db,
    }
}

/// A directory holding one payload, as a cache key does.
fn filled(path: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("payload"), b"cached").unwrap();
    path
}

fn intact(path: &Path) -> bool {
    std::fs::read(path.join("payload")).is_ok_and(|bytes| bytes == b"cached")
}

fn identity(path: &Path) -> Vec<u8> {
    DirectoryIdentity::capture(path).unwrap().encode().unwrap()
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

type Discovery = Result<Vec<PathBuf>, StorageError>;

fn unknown() -> Discovery {
    Err(StorageError::Unavailable {
        reason: "fixture cannot enumerate consumers".into(),
    })
}

/// A checkout whose preparation configuration cannot be read.
fn unreadable_checkout(root: &Path) -> PathBuf {
    let checkout = root.join("broken-checkout");
    std::fs::create_dir_all(checkout.join(".aethyme")).unwrap();
    std::fs::write(checkout.join(".aethyme/prepare.toml"), "invalid = [").unwrap();
    checkout
}

/// A checkout declaring a shared step, and the key it computes.
fn consumer(root: &Path) -> (PathBuf, String) {
    let checkout = root.join("consumer");
    std::fs::create_dir_all(checkout.join(".aethyme")).unwrap();
    std::fs::write(checkout.join("lock.txt"), "deps\n").unwrap();
    std::fs::write(
        checkout.join(".aethyme/prepare.toml"),
        "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
         inputs = [\"lock.txt\"]\noutputs = [\"out/\"]\ncache = \"repository_shared\"\n\
         required_for_hooks = false\n",
    )
    .unwrap();
    let key = crate::preparation::current_cache_key(&checkout)
        .unwrap()
        .unwrap();
    (checkout, key)
}

impl Fixture {
    fn sweep_with(
        &self,
        expected: Option<&[u8]>,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        cache: &Path,
        discover: impl FnMut(Instant) -> Discovery,
        observer: &mut impl FnMut() -> std::io::Result<()>,
    ) -> PreparationCacheSweepReport {
        sweep_preparation_cache_with_coverage_and_observer(
            cache,
            expected,
            binding,
            &self.db,
            Instant::now() + Duration::from_secs(120),
            (None, discover),
            observer,
        )
    }

    fn sweep(&self) -> PreparationCacheSweepReport {
        let main = self.root.join("main");
        self.discovering(|_| Ok(vec![main.clone()]))
    }

    fn discovering(
        &self,
        discover: impl FnMut(Instant) -> Discovery,
    ) -> PreparationCacheSweepReport {
        self.sweep_with(None, None, &self.cache, discover, &mut || Ok(()))
    }

    /// Run `change` at the second discovery, which the sweep makes while it
    /// holds the repository's lease, immediately before removing.
    fn changing_under_lease(
        &self,
        expected: Option<&[u8]>,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        cache: &Path,
        mut change: impl FnMut() -> Discovery,
    ) -> PreparationCacheSweepReport {
        let main = self.root.join("main");
        let mut calls = 0;
        let report = self.sweep_with(
            expected,
            binding,
            cache,
            |_| {
                calls += 1;
                if calls == 2 {
                    change()
                } else {
                    Ok(vec![main.clone()])
                }
            },
            &mut || Ok(()),
        );
        assert_eq!(calls, 2, "the change must happen under the lease");
        report
    }

    fn lease(
        &self,
        repository: &str,
    ) -> (crate::HostResourceCoordinator, crate::HostResourceGrant) {
        let request = preparation_cache_lease_request(
            repository,
            &self.cache,
            Instant::now() + Duration::from_secs(600),
        )
        .unwrap();
        let mut writer = crate::HostResourceCoordinator::open(&self.db).unwrap();
        let grant = writer.acquire(&request).unwrap();
        (writer, grant)
    }

    /// An in-cache debt witness for a store that still holds `old-cache`.
    fn witness_debt(&self, repository: &str) -> PathBuf {
        let store = self.cache.join(repository);
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("old-cache"), b"old").unwrap();
        let debt = RotationDebt::new(
            repository,
            &rotation_debt::new_transaction_id(),
            DirectoryIdentity::capture(&self.cache).unwrap(),
            DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        rotation_debt::publish(&self.cache, debt).unwrap();
        store
    }

    /// A debt record that cannot be decoded: its state is unknown.
    fn malformed_debt(&self, repository: &str) {
        std::fs::write(
            self.cache
                .join(format!(".aethyme-preparation-rotation-{repository}.json")),
            b"not a record",
        )
        .unwrap();
    }

    /// A debt known only to the host journal, not to the cache.
    fn journal_debt(&self) -> PathBuf {
        publish_external_rotation_journal_debt(&self.cache, &self.db, R);
        self.cache.join(R)
    }

    fn journal(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(rotation_journal::path_for_resource_db(&self.db).unwrap())
            .unwrap()
    }

    fn journal_rows(&self) -> i64 {
        self.journal()
            .query_row("SELECT count(*) FROM rotation_debt", [], |row| row.get(0))
            .unwrap()
    }
}

fn assert_refused(report: PreparationCacheSweepReport) {
    assert_eq!(report, PreparationCacheSweepReport::incomplete_empty());
}

#[test]
fn a_stale_root_identity_or_binding_is_refused_before_discovery() {
    let f = fixture();
    let entry = filled(f.cache.join(R).join(DEAD));
    let stale = identity(&f.root.join("main"));
    let discover = |_| -> Discovery { panic!("a refused root must not be inventoried") };
    assert_refused(f.sweep_with(Some(&stale), None, &f.cache, discover, &mut || Ok(())));
    assert!(intact(&entry));

    let outer = f.root.join("outer");
    std::fs::create_dir(&outer).unwrap();
    let binding = initialized_storage_cache_root_binding(&outer, &f.db);
    let bound = filled(binding.path.join(R).join(DEAD));
    change_cache_root_coordinator(&binding);
    let report = f.sweep_with(
        binding.identity.as_deref(),
        Some(&binding),
        &binding.path,
        discover,
        &mut || Ok(()),
    );
    assert_refused(report);
    assert!(intact(&bound));
}

#[test]
fn a_cache_root_that_is_a_file_or_a_link_is_refused() {
    let f = fixture();
    let entry = filled(f.cache.join(R).join(DEAD));
    let link = f.root.join("link");
    symlink(&f.cache, &link).unwrap();
    let file = f.root.join("file");
    std::fs::write(&file, b"not a cache").unwrap();
    for root in [&link, &file] {
        let discover = |_| -> Discovery { panic!("a refused root must not be inventoried") };
        assert_refused(f.sweep_with(None, None, root, discover, &mut || Ok(())));
    }
    assert!(intact(&entry));
    assert_eq!(std::fs::read(&file).unwrap(), b"not a cache");
}

#[test]
fn failed_or_empty_discovery_removes_nothing() {
    let f = fixture();
    let entry = filled(f.cache.join(R).join(DEAD));
    assert_refused(f.discovering(|_| unknown()));
    assert_refused(f.discovering(|_| Ok(Vec::new())));
    assert!(intact(&entry));
}

#[test]
fn a_cache_root_that_changes_during_discovery_is_refused() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 3] = [
        ("replaced by a link", |cache| {
            let aside = cache.with_file_name("aside");
            std::fs::rename(cache, &aside).unwrap();
            symlink(&aside, cache).unwrap();
        }),
        ("parent became unsearchable", |cache| {
            chmod(cache.parent().unwrap(), 0o000);
        }),
        ("became unreadable", |cache| chmod(cache, 0o100)),
    ];
    for (name, change) in changes {
        let f = fixture();
        // The cache sits one level down so that its parent can be locked.
        let parent = f.root.join("parent");
        let cache = parent.join("cache");
        let entry = filled(cache.join(R).join(DEAD));
        let main = f.root.join("main");
        let report = f.sweep_with(
            None,
            None,
            &cache,
            |_| {
                change(&cache);
                Ok(vec![main.clone()])
            },
            &mut || Ok(()),
        );
        chmod(&parent, 0o700);
        if !cache.is_symlink() {
            chmod(&cache, 0o700);
        }
        assert_eq!(
            report,
            PreparationCacheSweepReport::incomplete_empty(),
            "{name}"
        );
        assert!(intact(&entry), "{name}");
    }
}

#[test]
fn entries_of_unexpected_kind_or_name_are_left_in_place() {
    let f = fixture();
    let outside = filled(f.root.join("outside"));
    // Repository level: a file, a link, and a directory that is no digest.
    std::fs::write(f.cache.join("stray-file"), b"x").unwrap();
    symlink(&outside, f.cache.join(OTHER)).unwrap();
    let odd_repository = filled(f.cache.join("not-a-digest").join(DEAD));
    // Key level: the same three, beside one dead key that may go.
    let store = f.cache.join(R);
    let dead = filled(store.join(DEAD));
    std::fs::write(store.join("stray-file"), b"x").unwrap();
    symlink(&outside, store.join("dddddddddddd")).unwrap();
    let odd_key = filled(store.join("not-a-key"));

    let report = f.sweep();

    assert!(!report.complete);
    assert_eq!(report.entries_removed, 1);
    assert_eq!(report.bytes_reclaimed, 6);
    assert!(!dead.exists());
    assert!(intact(&outside));
    assert!(intact(&odd_repository));
    assert!(intact(&odd_key));
    assert!(f.cache.join("stray-file").is_file());
    assert!(f.cache.join(OTHER).is_symlink());
    assert!(store.join("stray-file").is_file());
    assert!(store.join("dddddddddddd").is_symlink());
}

#[test]
fn an_unreadable_repository_store_leaves_the_sweep_incomplete() {
    let f = fixture();
    let entry = filled(f.cache.join(R).join(DEAD));
    chmod(&f.cache.join(R), 0o000);
    let report = f.sweep();
    chmod(&f.cache.join(R), 0o700);
    assert_refused(report);
    assert!(intact(&entry));
}

#[cfg(target_os = "linux")]
#[test]
fn a_repository_name_that_is_not_text_stops_the_sweep() {
    use std::os::unix::ffi::OsStrExt;
    let f = fixture();
    let odd = filled(f.cache.join(std::ffi::OsStr::from_bytes(b"odd\xff")));
    assert_refused(f.sweep());
    assert!(intact(&odd));
}

#[test]
fn a_key_a_checkout_starts_naming_under_the_lease_is_kept() {
    let f = fixture();
    let (checkout, key) = consumer(&f.root);
    let entry = filled(f.cache.join(R).join(&key));
    let report = f.changing_under_lease(None, None, &f.cache, || Ok(vec![checkout.clone()]));
    assert_refused(report);
    assert!(intact(&entry));
}

#[test]
fn a_retired_store_that_gains_an_unmanaged_child_under_the_lease_is_kept() {
    let f = fixture();
    let retired = f.cache.join(format!("{R}{RETIRED_SUFFIX}"));
    let entry = filled(retired.join(DEAD));
    let main = f.root.join("main");
    let report = f.changing_under_lease(None, None, &f.cache, || {
        std::fs::write(retired.join("unmanaged"), b"x").unwrap();
        Ok(vec![main.clone()])
    });
    assert_refused(report);
    assert!(intact(&entry));
    assert!(retired.join("unmanaged").is_file());
}

/// Each change happens after the sweep chose the entry and took its lease. The
/// entry must survive, and the lease must be given back.
#[test]
fn state_that_changes_or_turns_unknown_under_the_lease_removes_nothing() {
    #[derive(Debug, Clone, Copy)]
    enum Change {
        DiscoveryFails,
        KeysUnknown,
        Unmeasurable,
        CacheRootReplaced,
        BindingInvalidated,
    }
    use Change::*;
    for retired in [false, true] {
        for change in [
            DiscoveryFails,
            KeysUnknown,
            Unmeasurable,
            CacheRootReplaced,
            BindingInvalidated,
        ] {
            let case = format!("retired={retired} change={change:?}");
            let f = fixture();
            let outer = f.root.join("outer");
            std::fs::create_dir(&outer).unwrap();
            let binding = initialized_storage_cache_root_binding(&outer, &f.db);
            let cache = binding.path.clone();
            let store = if retired {
                format!("{R}{RETIRED_SUFFIX}")
            } else {
                R.to_string()
            };
            let entry = filled(cache.join(&store).join(DEAD));
            let locked = entry.join("locked");
            std::fs::create_dir(&locked).unwrap();
            let main = f.root.join("main");
            let broken = unreadable_checkout(&f.root);
            // The bytes the sweep expects the root to still be. For the
            // replaced root, the binding is left out so that only the
            // identity can catch it.
            let expected = identity(&cache);
            let bound = (!matches!(change, CacheRootReplaced)).then_some(&binding);
            let aside = cache.with_file_name("aside");

            let report = f.changing_under_lease(Some(&expected), bound, &cache, || {
                match change {
                    DiscoveryFails => return unknown(),
                    KeysUnknown => return Ok(vec![broken.clone()]),
                    Unmeasurable => chmod(&locked, 0o000),
                    CacheRootReplaced => {
                        std::fs::rename(&cache, &aside).unwrap();
                        filled(cache.join(&store).join(DEAD));
                    }
                    BindingInvalidated => change_cache_root_coordinator(&binding),
                }
                Ok(vec![main.clone()])
            });

            if matches!(change, Unmeasurable) {
                chmod(&locked, 0o700);
            }
            assert_eq!(
                report,
                PreparationCacheSweepReport::incomplete_empty(),
                "{case}"
            );
            assert!(
                intact(&entry) || intact(&aside.join(&store).join(DEAD)),
                "{case}"
            );
            if matches!(change, CacheRootReplaced) {
                assert!(intact(&cache.join(&store).join(DEAD)), "{case}");
            }
            let request = preparation_cache_lease_request(
                R,
                &cache,
                Instant::now() + Duration::from_secs(600),
            )
            .unwrap();
            crate::HostResourceCoordinator::open(&f.db)
                .unwrap()
                .acquire(&request)
                .unwrap_or_else(|error| panic!("{case}: lease was not released: {error}"));
        }
    }
}

#[test]
fn a_key_or_store_replaced_by_a_link_under_the_lease_is_not_followed() {
    for replace_store in [false, true] {
        let f = fixture();
        let store = f.cache.join(R);
        filled(store.join(DEAD));
        let outside = filled(f.root.join("outside").join(DEAD));
        let main = f.root.join("main");
        let report = f.changing_under_lease(None, None, &f.cache, || {
            let (path, target) = if replace_store {
                (store.clone(), outside.parent().unwrap().to_path_buf())
            } else {
                (store.join(DEAD), outside.clone())
            };
            std::fs::rename(&path, f.root.join("aside")).unwrap();
            symlink(&target, &path).unwrap();
            Ok(vec![main.clone()])
        });
        assert_refused(report);
        assert!(intact(&outside), "replace_store={replace_store}");
    }
}

#[test]
fn a_removal_that_fails_is_reported_incomplete_and_finished_later() {
    for store in [R.to_string(), format!("{R}{RETIRED_SUFFIX}")] {
        let f = fixture();
        let entry = filled(f.cache.join(&store).join(DEAD));
        let main = f.root.join("main");
        let report = f.sweep_with(
            None,
            None,
            &f.cache,
            |_| Ok(vec![main.clone()]),
            &mut || Err(std::io::Error::other("injected unlink failure")),
        );
        assert_refused(report);
        assert!(intact(&entry), "{store}");

        let report = f.sweep();
        assert!(report.complete, "{store}: {report:?}");
        assert_eq!(report.entries_removed, 1, "{store}");
        assert!(!entry.exists(), "{store}");
    }
}

#[test]
fn an_unknown_debt_published_after_the_inventory_keeps_the_entry() {
    for store in [R.to_string(), format!("{R}{RETIRED_SUFFIX}")] {
        let f = fixture();
        let entry = filled(f.cache.join(&store).join(DEAD));
        let main = f.root.join("main");
        let report = f.discovering(|_| {
            f.malformed_debt(R);
            Ok(vec![main.clone()])
        });
        assert_refused(report);
        assert!(intact(&entry), "{store}");
    }
}

#[test]
fn an_unknown_debt_blocks_only_its_own_repository() {
    let f = fixture();
    let blocked = filled(f.cache.join(R).join(DEAD));
    let retired = filled(f.cache.join(format!("{R}{RETIRED_SUFFIX}")).join(DEAD));
    let other = filled(f.cache.join(OTHER).join(DEAD));
    f.malformed_debt(R);

    let report = f.sweep();

    assert!(!report.complete);
    assert_eq!(report.entries_removed, 1);
    assert!(intact(&blocked));
    assert!(intact(&retired));
    assert!(!other.exists());
}

#[test]
fn a_debt_whose_lease_is_busy_or_unavailable_stays_recorded() {
    for busy in [true, false] {
        let mut f = fixture();
        let store = f.witness_debt(R);
        let held = busy.then(|| f.lease(R));
        if !busy {
            f.db = f.root.join("missing/host-resources.db");
        }
        let other = filled(f.cache.join(OTHER).join(DEAD));

        let report = f.sweep();

        assert!(!report.complete, "busy={busy}");
        assert_eq!(std::fs::read(store.join("old-cache")).unwrap(), b"old");
        assert!(rotation_debt::read(&f.cache, R).unwrap().is_some());
        // A busy repository does not stop another one; with no lease
        // database at all, nothing may be removed.
        assert_eq!(other.exists(), !busy, "busy={busy}");
        assert_eq!(report.entries_removed, usize::from(busy), "busy={busy}");
        drop(held);
    }
}

#[test]
fn a_dead_entry_is_kept_when_no_lease_database_can_vouch_for_it() {
    for store in [R.to_string(), format!("{R}{RETIRED_SUFFIX}")] {
        let mut f = fixture();
        let entry = filled(f.cache.join(&store).join(DEAD));
        f.db = f.root.join("missing/host-resources.db");
        assert_refused(f.sweep());
        assert!(intact(&entry), "{store}");
        assert!(!f.db.exists());
    }
}

#[test]
fn an_unreadable_journal_refuses_the_whole_sweep() {
    let f = fixture();
    let store = f.journal_debt();
    let entry = filled(f.cache.join(OTHER).join(DEAD));
    let journal = rotation_journal::path_for_resource_db(&f.db).unwrap();
    for suffix in ["-wal", "-shm"] {
        let mut side = journal.clone().into_os_string();
        side.push(suffix);
        if let Err(error) = std::fs::remove_file(side) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
    }
    std::fs::write(&journal, vec![b'x'; 4096]).unwrap();

    assert_refused(f.sweep());

    assert!(intact(&entry));
    assert!(store.join("old-cache").is_file());
}

#[test]
fn a_journal_debt_for_a_replaced_cache_root_refuses_the_whole_sweep() {
    let f = fixture();
    f.journal_debt();
    std::fs::rename(&f.cache, f.root.join("aside")).unwrap();
    let entry = filled(f.cache.join(R).join(DEAD));

    assert_refused(f.sweep());

    assert!(intact(&entry));
    assert!(f.root.join("aside").join(R).join("old-cache").is_file());
    assert_eq!(f.journal_rows(), 1);
}

#[test]
fn a_journal_row_that_cannot_be_trusted_is_kept_and_nothing_of_its_store_removed() {
    let upper = "A".repeat(64);
    let damages = [
        format!("UPDATE rotation_debt SET repository='{upper}'"),
        "UPDATE rotation_debt SET payload=zeroblob(8193), \
         fresh_store_identity=zeroblob(1)"
            .to_string(),
        "UPDATE rotation_debt SET payload=X'00'".to_string(),
    ];
    for damage in damages {
        let f = fixture();
        let store = f.journal_debt();
        f.journal()
            .execute_batch(&format!("PRAGMA ignore_check_constraints=ON; {damage}"))
            .unwrap();

        let report = f.sweep();

        assert!(!report.complete, "{damage}: {report:?}");
        assert_eq!(report.entries_removed, 0, "{damage}");
        assert!(store.join("old-cache").is_file(), "{damage}");
        assert_eq!(f.journal_rows(), 1, "{damage}");
    }
}

#[test]
fn a_journal_debt_whose_lease_is_busy_or_unavailable_stays_pending() {
    for busy in [true, false] {
        let mut f = fixture();
        // The journal is found beside the database path, present or not.
        if !busy {
            f.db = f.root.join("host-state/absent.db");
        }
        let store = f.journal_debt();
        let held = busy.then(|| f.lease(R));

        let report = f.sweep();

        assert!(!report.complete, "busy={busy}: {report:?}");
        assert_eq!(report.filesystem_entries_reclaimed, 0, "busy={busy}");
        assert!(store.join("old-cache").is_file(), "busy={busy}");
        assert_eq!(f.journal_rows(), 1, "busy={busy}");
        drop(held);
    }
}

#[test]
fn a_journal_that_cannot_be_written_leaves_the_debt_pending() {
    let f = fixture();
    let store = f.journal_debt();
    let journal = rotation_journal::path_for_resource_db(&f.db).unwrap();
    chmod(&journal, 0o400);

    let report = f.sweep();

    chmod(&journal, 0o600);
    assert!(!report.complete, "{report:?}");
    assert!(store.join("old-cache").is_file());
    assert_eq!(f.journal_rows(), 1);
}

#[test]
fn a_partial_inventory_recovers_exact_debts_but_never_acknowledges_the_lap() {
    let f = fixture();
    let store = f.journal_debt();
    // A staging name too short to say which repository it belongs to.
    std::fs::write(f.cache.join(".aethyme-preparation-stage-short"), b"x").unwrap();
    let retired = filled(f.cache.join(format!("{OTHER}{RETIRED_SUFFIX}")).join(DEAD));

    let report = f.sweep();

    assert!(!report.complete, "{report:?}");
    assert!(
        !store.join("old-cache").exists(),
        "the exact row is recovered"
    );
    assert!(
        intact(&retired),
        "a partial inventory blocks retired stores"
    );
    assert_eq!(
        rotation_journal::probe(&f.db, &f.cache, Some(&identity(&f.cache))).unwrap(),
        Some(rotation_journal::JournalProbe::Pending),
        "the lap stays unacknowledged"
    );
}

const PACKAGES: &str = crate::preparation::package_store::SHARED_PACKAGE_STORE_DIR;

/// The repository's shared package store, with a cap record `age` old.
fn package_store(f: &Fixture, cap: &str, age: Duration) -> PathBuf {
    let store = filled(f.cache.join(R).join(PACKAGES));
    let record = store.join(crate::preparation::package_store::STORE_CAP_FILE);
    std::fs::write(&record, cap).unwrap();
    std::fs::File::options()
        .write(true)
        .open(record)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
    store
}

fn store_names(f: &Fixture) -> Vec<String> {
    std::fs::read_dir(f.cache.join(R))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

const EIGHT_DAYS: Duration = Duration::from_secs(8 * 24 * 60 * 60);

#[test]
fn a_shared_package_store_in_recent_use_and_under_its_cap_is_kept() {
    let f = fixture();
    let store = package_store(&f, "1000000", Duration::ZERO);
    assert!(
        !crate::preparation::package_store::volume_under_pressure(&store),
        "this case needs a volume above the free-space reserve"
    );
    let report = f.sweep();
    assert!(report.complete, "{report:?}");
    assert_eq!(report.entries_removed, 0);
    assert!(intact(&store));
}

#[test]
fn an_idle_or_over_cap_shared_package_store_is_rotated_and_removed() {
    for (cap, age) in [("1000000", EIGHT_DAYS), ("1", Duration::ZERO)] {
        let f = fixture();
        package_store(&f, cap, age);
        let report = f.sweep();
        assert!(report.complete, "cap={cap}: {report:?}");
        assert_eq!(report.entries_removed, 1, "cap={cap}");
        assert!(report.filesystem_entries_reclaimed >= 3, "cap={cap}");
        assert!(
            store_names(&f).is_empty(),
            "cap={cap}: {:?}",
            store_names(&f)
        );
    }
}

#[test]
fn a_shared_package_store_is_not_rotated_without_its_exclusive_lease() {
    let f = fixture();
    let store = package_store(&f, "1", EIGHT_DAYS);
    let held = f.lease(R);
    assert_refused(f.sweep());
    assert!(intact(&store));
    drop(held);
}

#[test]
fn a_shared_package_store_that_cannot_be_renamed_stays_in_place() {
    let f = fixture();
    let store = package_store(&f, "1", EIGHT_DAYS);
    chmod(&f.cache.join(R), 0o500);
    let report = f.sweep();
    chmod(&f.cache.join(R), 0o700);
    assert_refused(report);
    assert!(intact(&store));
}

#[test]
fn a_retired_package_store_that_cannot_be_removed_keeps_the_sweep_incomplete() {
    for rotating in [true, false] {
        let f = fixture();
        let store = if rotating {
            package_store(&f, "1", EIGHT_DAYS)
        } else {
            filled(f.cache.join(R).join("packages-retired-1-2"))
        };
        let locked = filled(store.join("locked"));
        chmod(&locked, 0o500);

        let report = f.sweep();

        let left = store_names(&f);
        assert_eq!(left.len(), 1, "rotating={rotating}: {left:?}");
        assert!(left[0].starts_with("packages-retired-"), "{left:?}");
        let locked = f.cache.join(R).join(&left[0]).join("locked");
        assert!(intact(&locked), "rotating={rotating}");
        chmod(&locked, 0o700);
        assert!(!report.complete, "rotating={rotating}");
        assert_eq!(report.entries_removed, 0, "rotating={rotating}");

        let report = f.sweep();
        assert!(report.complete, "rotating={rotating}: {report:?}");
        assert!(store_names(&f).is_empty(), "rotating={rotating}");
    }
}

/// The lease is given out by a database that exists. With none at the path, or
/// a link standing in for it, nothing is removed and none is created.
#[test]
fn nothing_is_removed_without_a_regular_lease_database() {
    for linked in [false, true] {
        for store in [R.to_string(), format!("{R}{RETIRED_SUFFIX}")] {
            let mut f = fixture();
            let entry = filled(f.cache.join(&store).join(DEAD));
            let path = f.root.join("lease.db");
            if linked {
                symlink(&f.db, &path).unwrap();
            }
            f.db = path;

            assert_refused(f.sweep());

            assert!(intact(&entry), "linked={linked} {store}");
            assert_eq!(f.db.exists(), linked, "linked={linked} {store}");
        }

        let mut f = fixture();
        let witnessed = f.witness_debt(R);
        let other = filled(f.cache.join(OTHER).join(DEAD));
        let path = f.root.join("lease.db");
        if linked {
            symlink(&f.db, &path).unwrap();
        }
        f.db = path;

        assert_refused(f.sweep());

        assert!(intact(&other), "linked={linked}");
        assert!(witnessed.join("old-cache").is_file(), "linked={linked}");
        assert!(rotation_debt::read(&f.cache, R).unwrap().is_some());
    }
}

/// Once the captured cache root stops being the one that was bound, the sweep
/// removes nothing more: neither the next key nor the next repository.
#[test]
fn a_binding_that_changes_during_a_removal_stops_every_later_removal() {
    let second_key = "dddddddddddd";
    let stores = [
        [(R.to_string(), DEAD), (R.to_string(), second_key)],
        [(R.to_string(), DEAD), (OTHER.to_string(), DEAD)],
        [
            (format!("{R}{RETIRED_SUFFIX}"), DEAD),
            (format!("{OTHER}{RETIRED_SUFFIX}"), DEAD),
        ],
    ];
    for entries in stores {
        let f = fixture();
        let outer = f.root.join("outer");
        std::fs::create_dir(&outer).unwrap();
        let binding = initialized_storage_cache_root_binding(&outer, &f.db);
        let paths = entries
            .iter()
            .map(|(store, key)| filled(binding.path.join(store).join(key)))
            .collect::<Vec<_>>();
        let main = f.root.join("main");
        let mut unlinks = 0;

        let report = f.sweep_with(
            None,
            Some(&binding),
            &binding.path,
            |_| Ok(vec![main.clone()]),
            &mut || {
                unlinks += 1;
                if unlinks == 1 {
                    change_cache_root_coordinator(&binding);
                }
                Ok(())
            },
        );

        assert_refused(report);
        assert_eq!(unlinks, 1, "{entries:?}: a later entry was touched");
        for path in paths {
            assert!(intact(&path), "{}", path.display());
        }
    }
}

/// A lease that cannot be given back leaves the pass incomplete, so it is run
/// again, even though the entry is gone.
#[test]
fn a_lease_that_cannot_be_released_leaves_the_sweep_incomplete() {
    for store in [R.to_string(), format!("{R}{RETIRED_SUFFIX}")] {
        let f = fixture();
        let entry = filled(f.cache.join(&store).join(DEAD));
        let main = f.root.join("main");
        let mut superseded = false;

        let report = f.sweep_with(
            None,
            None,
            &f.cache,
            |_| Ok(vec![main.clone()]),
            &mut || {
                if !superseded {
                    superseded = true;
                    let changed = rusqlite::Connection::open(&f.db)
                        .unwrap()
                        .execute(
                            "UPDATE resource_leases SET generation = generation + 1000",
                            [],
                        )
                        .unwrap();
                    assert_eq!(changed, 1);
                }
                Ok(())
            },
        );

        assert!(!report.complete, "{store}: {report:?}");
        assert_eq!(report.entries_removed, 1, "{store}");
        assert!(!entry.exists(), "{store}");
    }
}

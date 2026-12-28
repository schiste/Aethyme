//! Pruning superseded build units from a managed cargo target before the
//! whole tree is rotated.
//!
//! A managed gate cache that outgrows `max_bytes` used to be renamed aside
//! and deleted whole, so the next gate rebuilt everything from nothing. Most
//! of what makes it grow is not what the next build needs: every release
//! bumps the workspace version, which gives every workspace crate a new
//! metadata hash, and cargo keeps the previous generation's artefacts beside
//! the new ones. On 2026-11-21 the busiest shared target held 14.6 GiB, of
//! which 10.2 GiB were such superseded generations.
//!
//! A cargo unit is `.fingerprint/<package>-<hash>/` plus the `deps/` and
//! `examples/` files and the `build/<package>-<hash>/` directory carrying the
//! same hash; since Cargo 1.100 it is the one directory
//! `build/<package>/<hash>/`, and both layouts are read ([`unit_layout`]).
//! Units of one package with the same unit kinds (the hash files
//! in the fingerprint directory: `lib-x`, `test-lib-x`, `bin-y`,
//! `build-script-build-script-build`, `run-build-script-build-script-build`
//! ...) are generations of each other. An older generation is a candidate
//! only when nothing has read its fingerprint since the newest generation
//! was built: every cargo build that considers a unit reads its fingerprint
//! to decide freshness (and, for a unit's dependencies, theirs too), so a
//! generation a live build still uses -- one dependency in two feature sets,
//! or a build-script run whose `out` directory a kept unit compiles against
//! -- shows a later access time and is kept. Candidates go oldest first, only
//! until the requested number of bytes is staged or the deadline passes.
//!
//! Nothing is deleted here. Each pruned unit is renamed into one staging
//! directory on the same volume, fingerprint first (a unit in a directory of
//! its own goes in one rename), so an interrupted prune
//! leaves a unit cargo rebuilds, never one cargo trusts without its outputs.
//! The caller hands the staging directory to a deferred deleter. The caller
//! holds the cache's exclusive lease, so no build is using the tree.
//! Anything unexpected (an unreadable entry, a name that is not a cargo unit,
//! a rename that fails) is left in place; the caller still rotates the tree
//! when pruning did not bring it under its ceiling.
//!
//! [`UnitScope::Worker`] (the storage worker's prune of gate caches and of
//! the Cargo targets it manages) limits candidates to local packages --
//! workspace members and other path packages -- by the target's own records:
//! a unit's dep-info file
//! (`<name>-<hash>.d`, beside its outputs) lists the sources it was built from, and cargo
//! builds a registry or git dependency from its own source directories
//! (`<cargo home>/registry/src/...`, `<cargo home>/git/checkouts/...`). A
//! package is local only when some candidate unit's dep-info names sources
//! and none names a registry or git source; a package without readable
//! dep-info is never a candidate.
//!
//! The worker's in-use signal is also stricter than "nothing read it since
//! its successor was built" ([`worker_prunable`]): under `relatime` (and
//! other lazy access-time updates) a read is recorded only when the
//! previous recorded access is older than the file's modification or a day
//! old, so a generation read again soon after an earlier read keeps the
//! earlier time and looked unused. A superseded generation is pruned only
//! once its last recorded access (or modification) is older than the
//! artifact max age (a day when that is off). In a gate cache that signal
//! is also written, not just read: every gate advances the sources of the
//! tree it tests (#391), so cargo rebuilds -- rewrites -- every local unit
//! the gate uses.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

mod prune_removal;
mod source_origin;
mod superseded_verdict;
mod unit_layout;
#[cfg(test)]
mod unit_layout_tests;
mod unit_listing;
mod worker_checks;

pub(crate) use prune_removal::{prune_superseded_units, prune_superseded_units_in, rebuilt_units};
#[cfg(test)]
use source_origin::{SourceOrigin, origin_of_dep_info};
use source_origin::{local_packages, outputs_by_hash};
use superseded_verdict::superseded_units;
pub(crate) use unit_layout::last_unit_write;
use unit_layout::{UnitLayout, unit_directories, unit_outputs};
pub(crate) use unit_listing::profiles;
use unit_listing::{is_real_directory, unit_name};
pub(crate) use worker_checks::{ACCESS_TIME_WINDOW, worker_prunable};

/// What one prune staged.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct PruneOutcome {
    /// Superseded units moved into the staging directory.
    pub(crate) units: u64,
    /// Logical bytes of the regular files staged, the measure `max_bytes`
    /// is compared with. A unit's `build/` directory is not walked to size
    /// it and counts zero.
    pub(crate) bytes: u64,
    /// Superseded units found, staged or not.
    pub(crate) candidates: u64,
    /// The deadline passed before enough bytes were staged.
    pub(crate) deadline_stopped: bool,
    /// The staged units as `<profile>/.fingerprint/<package>-<hash>` or
    /// `<profile>/build/<package>/<hash>` relative to the target, to tell later whether cargo rebuilt one.
    pub(crate) staged: Vec<String>,
    /// Superseded units left alone because their package is not local
    /// ([`UnitScope::Worker`] only; not counted in `candidates`).
    pub(crate) not_local: u64,
    /// Superseded local units left alone because they were used within the
    /// rule's `unused_for` ([`UnitScope::Worker`] only; not counted in
    /// `candidates`).
    pub(crate) in_use: u64,
}

/// Which superseded units may be pruned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnitScope {
    /// Any package's, once nothing read it since its successor was built
    /// (the gate's own prune of a cache over its ceiling).
    Any,
    /// The storage worker's: local packages' only (workspace members and
    /// other path packages, by their dep-info files), once unused for the
    /// rule's time ([`worker_prunable`]).
    Worker(WorkerRule),
}

/// When the storage worker may prune a superseded local generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerRule {
    pub(crate) now: SystemTime,
    /// How long its last recorded access (or modification) must be past:
    /// the artifact max age, or [`ACCESS_TIME_WINDOW`] when that is off.
    pub(crate) unused_for: Duration,
}

struct Unit {
    layout: UnitLayout,
    profile: PathBuf,
    package: String,
    profile_name: String,
    directory_name: String,
    hash: String,
    built_at: SystemTime,
    read_at: SystemTime,
    /// When the newest generation of its package and kinds was built.
    successor_built_at: SystemTime,
    /// Logical bytes of the fingerprint directory's files.
    bytes: u64,
}

/// A `deps/` or `examples/` entry of one unit and its logical size, from
/// the listing's own metadata.
struct Output {
    path: PathBuf,
    bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const OLD: &str = "aaaaaaaaaaaaaaaa";
    const NEW: &str = "bbbbbbbbbbbbbbbb";
    const ALTERNATE: &str = "cccccccccccccccc";
    const SOLE: &str = "dddddddddddddddd";

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds)
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn file(path: &Path, bytes: usize, modified: SystemTime, accessed: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0_u8; bytes]).unwrap();
        let handle = std::fs::File::options().write(true).open(path).unwrap();
        handle
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(modified)
                    .set_accessed(accessed),
            )
            .unwrap();
    }

    /// One library unit: its fingerprint (built at `built`, last read at
    /// `read`), a `bytes`-long rlib and a dep-info file.
    fn unit(profile: &Path, package: &str, hash: &str, built: u64, read: u64, bytes: usize) {
        let fingerprint = profile
            .join(".fingerprint")
            .join(format!("{package}-{hash}"));
        let crate_name = package.replace('-', "_");
        for name in [
            format!("lib-{crate_name}"),
            format!("lib-{crate_name}.json"),
            format!("dep-lib-{crate_name}"),
        ] {
            file(&fingerprint.join(name), 8, at(built), at(read));
        }
        file(
            &profile
                .join("deps")
                .join(format!("lib{crate_name}-{hash}.rlib")),
            bytes,
            at(built),
            at(read),
        );
        file(
            &profile.join("deps").join(format!("{crate_name}-{hash}.d")),
            4,
            at(built),
            at(read),
        );
    }

    /// One build-script run unit: its fingerprint and its `out` directory.
    fn run_unit(profile: &Path, package: &str, hash: &str, built: u64, read: u64) {
        let name = format!("{package}-{hash}");
        let fingerprint = profile.join(".fingerprint").join(&name);
        for kind in [
            "run-build-script-build-script-build",
            "run-build-script-build-script-build.json",
        ] {
            file(&fingerprint.join(kind), 8, at(built), at(read));
        }
        file(
            &profile.join("build").join(&name).join("out/generated.rs"),
            32,
            at(built),
            at(read),
        );
    }

    fn staged_names(staging: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(staging)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn stages_only_generations_nobody_read_since_their_successor_was_built() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let staging = tmp.path().join("staging");
        let profile = target.join("debug");
        // A workspace crate, superseded by a version bump and never read again.
        unit(&profile, "work-crate", OLD, 10, 20, 1_000);
        unit(&profile, "work-crate", NEW, 100, 110, 1_000);
        // A dependency built in two feature sets that builds still alternate
        // between: the older one was read after the newer one was built.
        unit(&profile, "dependency", ALTERNATE, 10, 150, 500);
        unit(&profile, "dependency", NEW, 100, 120, 500);
        // A crate with one generation only.
        unit(&profile, "alone", SOLE, 10, 10, 700);
        // A build script output for the superseded workspace generation.
        file(
            &profile.join(format!("build/work-crate-{OLD}/output")),
            50,
            at(10),
            at(10),
        );

        let outcome = prune_superseded_units(&target, &staging, u64::MAX, later());

        assert_eq!(outcome.candidates, 1);
        assert_eq!(outcome.units, 1);
        assert!(!outcome.deadline_stopped);
        // The fingerprint and both deps files; the build directory is moved
        // but not walked to size it.
        assert_eq!(outcome.bytes, 3 * 8 + 1_000 + 4);
        assert_eq!(
            outcome.staged,
            vec![format!("debug/.fingerprint/work-crate-{OLD}")]
        );
        // Moved, not deleted: the fingerprint first.
        let staged = staged_names(&staging);
        assert_eq!(staged.len(), 4, "{staged:?}");
        assert_eq!(staged[0], format!("000001-work-crate-{OLD}"));
        assert!(staged.contains(&format!("000004-work-crate-{OLD}")));
        for gone in [
            format!(".fingerprint/work-crate-{OLD}"),
            format!("deps/libwork_crate-{OLD}.rlib"),
            format!("deps/work_crate-{OLD}.d"),
            format!("build/work-crate-{OLD}"),
        ] {
            assert!(!profile.join(&gone).exists(), "{gone} must be staged");
        }
        for kept in [
            format!(".fingerprint/work-crate-{NEW}"),
            format!("deps/libwork_crate-{NEW}.rlib"),
            format!(".fingerprint/dependency-{ALTERNATE}"),
            format!("deps/libdependency-{ALTERNATE}.rlib"),
            format!(".fingerprint/dependency-{NEW}"),
            format!(".fingerprint/alone-{SOLE}"),
            format!("deps/libalone-{SOLE}.rlib"),
        ] {
            assert!(profile.join(&kept).exists(), "{kept} must be kept");
        }
        assert_eq!(rebuilt_units(&target, &outcome.staged), 0);
        // Cargo rebuilding the very unit is what the rebuild count reports.
        unit(&profile, "work-crate", OLD, 200, 200, 1_000);
        assert_eq!(rebuilt_units(&target, &outcome.staged), 1);
        assert_eq!(rebuilt_units(&target, &["../escape".to_string()]), 0);
    }

    /// A build-script run whose `out` directory a kept unit compiles against
    /// is read by every build of that unit, so it is kept even though a newer
    /// run generation exists.
    #[test]
    fn keeps_a_build_script_run_a_kept_unit_still_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let staging = tmp.path().join("staging");
        let profile = target.join("debug");
        run_unit(&profile, "native-sys", OLD, 10, 150);
        run_unit(&profile, "native-sys", NEW, 100, 110);
        unit(&profile, "native-user", SOLE, 10, 150, 100);

        let outcome = prune_superseded_units(&target, &staging, u64::MAX, later());

        assert_eq!(outcome.candidates, 0);
        assert_eq!(outcome.units, 0);
        assert!(
            profile
                .join(format!("build/native-sys-{OLD}/out/generated.rs"))
                .is_file()
        );
        assert!(!staging.exists(), "nothing staged, nothing created");
    }

    #[test]
    fn stops_once_enough_bytes_are_staged_oldest_generation_first() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let profile = target.join("debug");
        unit(&profile, "first", OLD, 10, 10, 1_000);
        unit(&profile, "first", NEW, 100, 100, 1_000);
        unit(&profile, "second", OLD, 20, 20, 1_000);
        unit(&profile, "second", NEW, 100, 100, 1_000);

        let outcome = prune_superseded_units(&target, &tmp.path().join("staging"), 500, later());

        assert_eq!(outcome.candidates, 2);
        assert_eq!(outcome.units, 1);
        assert!(!profile.join(format!(".fingerprint/first-{OLD}")).exists());
        assert!(profile.join(format!(".fingerprint/second-{OLD}")).exists());
        assert_eq!(
            prune_superseded_units(&target, &tmp.path().join("unused"), 0, later()),
            PruneOutcome::default()
        );
    }

    #[test]
    fn a_passed_deadline_stages_nothing_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let profile = target.join("debug");
        unit(&profile, "first", OLD, 10, 10, 1_000);
        unit(&profile, "first", NEW, 100, 100, 1_000);

        let outcome = prune_superseded_units(
            &target,
            &tmp.path().join("staging"),
            u64::MAX,
            Instant::now(),
        );

        assert_eq!(outcome.candidates, 1);
        assert_eq!(outcome.units, 0);
        assert!(outcome.deadline_stopped);
        assert!(profile.join(format!(".fingerprint/first-{OLD}")).exists());
    }

    fn dep_info(profile: &Path, package: &str, hash: &str, source: &str) {
        let crate_name = package.replace('-', "_");
        let deps = profile.join("deps");
        std::fs::write(
            deps.join(format!("{crate_name}-{hash}.d")),
            format!(
                "{}: {source}\n\n{source}:\n",
                deps.join(format!("lib{crate_name}-{hash}.rlib")).display()
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_dep_info_names_a_local_or_an_external_origin() {
        use SourceOrigin::*;
        for (text, origin) in [
            (
                "/t/deps/libx-1.rlib: crates/x/src/lib.rs crates/x/src/a.rs\n",
                Some(Local),
            ),
            (
                "/t/deps/libx-1.rlib: /repo/crates/x/src/lib.rs\n",
                Some(Local),
            ),
            (
                "/t/deps/libserde-1.rlib: /home/u/.cargo/registry/src/index.crates.io-1/serde-1.0.0/src/lib.rs\n",
                Some(External),
            ),
            (
                "/t/deps/libdep-1.rlib: /home/u/.cargo/git/checkouts/dep-1/abc/src/lib.rs\n",
                Some(External),
            ),
            (
                "C:\\t\\deps\\libx-1.rlib: C:\\Users\\u\\.cargo\\registry\\src\\i\\x-1\\src\\lib.rs\n",
                Some(External),
            ),
            ("/t/deps/libx-1.rlib:\n", None),
            ("", None),
            ("not a rule\n", None),
        ] {
            assert_eq!(origin_of_dep_info(text), origin, "{text}");
        }
    }

    /// The storage worker's scope prunes superseded units of local packages
    /// only: never a registry dependency's, nor a package whose dep-info
    /// cannot tell.
    #[test]
    fn the_local_scope_prunes_only_superseded_local_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let staging = tmp.path().join("staging");
        let profile = target.join("debug");
        // Unit hashes are unique in a cargo target.
        const DEP_OLD: &str = "1111111111111111";
        const DEP_NEW: &str = "2222222222222222";
        const UNKNOWN_OLD: &str = "3333333333333333";
        const UNKNOWN_NEW: &str = "4444444444444444";
        unit(&profile, "work-crate", OLD, 10, 20, 1_000);
        unit(&profile, "work-crate", NEW, 100, 110, 1_000);
        dep_info(&profile, "work-crate", OLD, "crates/work-crate/src/lib.rs");
        unit(&profile, "registry-dep", DEP_OLD, 10, 20, 500);
        unit(&profile, "registry-dep", DEP_NEW, 100, 110, 500);
        dep_info(
            &profile,
            "registry-dep",
            DEP_OLD,
            "/home/u/.cargo/registry/src/index.crates.io-1/registry-dep-1.0.0/src/lib.rs",
        );
        // An empty dep-info says nothing: the package is not judged local.
        unit(&profile, "unknown", UNKNOWN_OLD, 10, 20, 300);
        unit(&profile, "unknown", UNKNOWN_NEW, 100, 110, 300);
        std::fs::write(profile.join(format!("deps/unknown-{UNKNOWN_OLD}.d")), "").unwrap();

        let outcome = prune_superseded_units_in(
            &target,
            &staging,
            u64::MAX,
            later(),
            UnitScope::Worker(WorkerRule {
                now: at(110) + ACCESS_TIME_WINDOW,
                unused_for: ACCESS_TIME_WINDOW,
            }),
        );

        assert_eq!(outcome.candidates, 1);
        assert_eq!(outcome.not_local, 2);
        assert_eq!(outcome.in_use, 0);
        assert_eq!(
            outcome.staged,
            vec![format!("debug/.fingerprint/work-crate-{OLD}")]
        );
        assert!(
            !profile
                .join(format!("deps/libwork_crate-{OLD}.rlib"))
                .exists()
        );
        for kept in [
            format!(".fingerprint/work-crate-{NEW}"),
            format!(".fingerprint/registry-dep-{DEP_OLD}"),
            format!("deps/libregistry_dep-{DEP_OLD}.rlib"),
            format!(".fingerprint/unknown-{UNKNOWN_OLD}"),
        ] {
            assert!(profile.join(&kept).exists(), "{kept} must be kept");
        }
    }

    /// The worker's rule: local packages only, and only once the last
    /// recorded access is past `unused_for`, however it relates to the
    /// successor's build (a lazily updated access time may lag a day).
    #[test]
    fn the_worker_rule_needs_a_local_package_unused_for_its_time() {
        let rule = WorkerRule {
            now: at(1_000_000),
            unused_for: ACCESS_TIME_WINDOW,
        };
        let day = ACCESS_TIME_WINDOW.as_secs();
        assert!(worker_prunable(rule, true, at(1_000_000 - day)));
        assert!(worker_prunable(rule, true, at(10)));
        assert!(!worker_prunable(rule, true, at(1_000_000 - day + 1)));
        assert!(
            !worker_prunable(rule, false, at(10)),
            "never a dependency's"
        );
        // An access time ahead of the clock is not "unused".
        assert!(!worker_prunable(rule, true, at(2_000_000)));
    }

    /// Finding (b) of #2041: a generation read again after its successor was
    /// built can keep an earlier access time under `relatime`. The legacy
    /// rule ("not read since the successor was built") prunes it; the
    /// worker's keeps it until its last recorded access is a day old.
    #[test]
    fn a_generation_read_within_the_access_window_is_kept_by_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let profile = target.join("debug");
        unit(&profile, "work-crate", OLD, 10, 20, 1_000);
        unit(&profile, "work-crate", NEW, 100, 110, 1_000);
        std::fs::write(
            profile.join(format!("deps/work_crate-{OLD}.d")),
            format!("/t/deps/libwork_crate-{OLD}.rlib: crates/work/src/lib.rs\n"),
        )
        .unwrap();
        let rule = |now: SystemTime| {
            UnitScope::Worker(WorkerRule {
                now,
                unused_for: ACCESS_TIME_WINDOW,
            })
        };
        // An hour after the successor: the legacy rule would prune it.
        let kept = prune_superseded_units_in(
            &target,
            &tmp.path().join("staging-1"),
            u64::MAX,
            later(),
            rule(at(110 + 3_600)),
        );
        assert_eq!((kept.units, kept.in_use), (0, 1));
        assert!(
            profile
                .join(format!(".fingerprint/work-crate-{OLD}"))
                .exists()
        );
        // A day after its last recorded access: pruned.
        let pruned = prune_superseded_units_in(
            &target,
            &tmp.path().join("staging-2"),
            u64::MAX,
            later(),
            rule(at(20) + ACCESS_TIME_WINDOW),
        );
        assert_eq!(pruned.units, 1);
        assert!(
            !profile
                .join(format!(".fingerprint/work-crate-{OLD}"))
                .exists()
        );
        assert!(
            profile
                .join(format!(".fingerprint/work-crate-{NEW}"))
                .exists()
        );
    }

    #[test]
    fn leaves_a_tree_that_is_not_a_cargo_target_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        std::fs::create_dir_all(target.join("debug/deps")).unwrap();
        std::fs::write(target.join("large"), b"1234").unwrap();
        std::fs::write(target.join("debug/deps/libx-aaaaaaaaaaaaaaaa.rlib"), b"1").unwrap();

        assert_eq!(
            prune_superseded_units(&target, &tmp.path().join("staging"), u64::MAX, later()),
            PruneOutcome::default()
        );
        assert!(target.join("large").exists());
        assert!(
            target
                .join("debug/deps/libx-aaaaaaaaaaaaaaaa.rlib")
                .exists()
        );
    }
}

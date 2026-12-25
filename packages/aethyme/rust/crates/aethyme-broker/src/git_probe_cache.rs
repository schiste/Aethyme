//! A per-user record of the wrapper probe's verdict on each Git binary, so
//! that the probe runs once per binary rather than once per process.
//!
//! Every `aethyme` process that runs Git first proves its candidate `git` is
//! not a wrapper that decorates porcelain output or rewrites exit codes
//! (#176, #178): about ten Git processes in a temporary repository. Hooks fire
//! on every agent tool use, so on a busy machine that was 25 Git spawns a
//! second and 150-250 ms on every command, spent re-proving the same files.
//!
//! The record holds acceptances and rejections, each only for exactly the file
//! that was probed under exactly the environment it was probed in:
//!
//! - **Keyed on everything that selects the bytes that run.** The candidate's
//!   absolute PATH spelling; device, inode, size, mode, mtime and ctime (to the
//!   nanosecond) of that path and of every symlink hop to the final file; the
//!   probe's own version; the user id; a digest of `PATH` (a forwarder, script
//!   or binary, resolves what it runs through it); a digest of the dynamic
//!   loader variables (`DYLD_*`, `LD_PRELOAD`, `LD_LIBRARY_PATH`); and for the
//!   macOS `/usr/bin/git` shim, `DEVELOPER_DIR`, the `xcode-select` link and
//!   the selected developer directory's own `git`. A hit needs every field to
//!   match exactly.
//! - **A cached rejection fails safe.** It skips the candidate exactly as a
//!   fresh rejection would, so the worst a stale one can do is pass over a
//!   binary that has since become honest -- and changing that binary changes
//!   its key. A probe that could not run (`Unusable`) is never recorded.
//! - **Bounded in time.** Entries expire after [`CACHE_TTL`]. What a key cannot
//!   see is a wrapper whose behaviour changes while its file and the keyed
//!   environment do not (it reads a config file or another variable), and
//!   shared libraries the binary loads. The expiry bounds how long that can go
//!   unnoticed by commands that cannot delete; anything that deletes on Git
//!   evidence re-proves a cached acceptance first (see
//!   `git::ensure_fresh_git_verdict`).
//! - **Distrusted unless it is plainly ours.** The file must be a regular file
//!   (never a symlink), owned by this user, mode 0600, in a directory owned by
//!   this user that nobody else can write, below a size and entry cap, and
//!   parse completely. Anything else is treated as absent: probe, never trust.
//!
//! `AETHYME_GIT_PROBE_CACHE=off` disables reading and writing it. An
//! environment variable can only ever force a probe here, never supply a
//! verdict.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod cache_file;
mod cache_write;
mod clock;
mod identity_chain;
mod probe_directory_checks;
mod probe_directory_removal;
mod program_identity;
mod verdicts;

use cache_file::read_cache;
#[cfg(unix)]
#[cfg(test)]
use cache_file::read_cache_owned_by;
use cache_write::write_cache;
pub(crate) use clock::effective_uid;
use clock::unix_ms;
#[cfg(all(test, target_os = "macos"))]
use identity_chain::identity_chain;
pub(crate) use identity_chain::program_key_with;
#[cfg(unix)]
use probe_directory_checks::is_stale_probe_directory;
#[cfg(test)]
pub(crate) use probe_directory_removal::sweep_probe_directories_in;
pub(crate) use probe_directory_removal::{PROBE_DIRECTORY_PREFIX, sweep_stale_probe_directories};
#[cfg(test)]
pub(crate) use probe_directory_removal::{ProbeDirectorySweep, STALE_PROBE_DIRECTORY_AGE};
use program_identity::sha256_hex;
pub(crate) use program_identity::{SystemSelectors, program_key};
pub(crate) use verdicts::{forget, lookup, record};

/// Bump whenever `porcelain_probe` asks a different question: an acceptance
/// recorded by an older probe proves nothing about the new one.
pub(crate) const PROBE_VERSION: u32 = 1;

/// How long an acceptance is trusted without re-probing.
///
/// A day bounds the residual -- a wrapper whose behaviour changes without its
/// file changing -- to one working day for commands that cannot discard work,
/// while costing one probe (about ten Git spawns) per binary per day instead of
/// one per process: tens of thousands fewer spawns a day on a busy machine.
/// Shorter windows buy little, because every destructive command probes fresh
/// regardless; longer ones stretch the residual for no measurable saving.
pub(crate) const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// `off`, `0`, `false` or `no` disables the cache for this process.
pub(crate) const CACHE_ENV: &str = "AETHYME_GIT_PROBE_CACHE";

const CACHE_DIRECTORY: &str = "git-probe";

const CACHE_FILE: &str = "verdicts.json";

const CACHE_SCHEMA: u32 = 2;

const MAX_ENTRIES: usize = 32;

const MAX_FILE_BYTES: u64 = 64 * 1024;

const MAX_SYMLINK_HOPS: usize = 40;

/// An acceptance dated further ahead than this is not one this host wrote
/// under a sane clock; treat the file as invalid rather than trust it longer.
const FUTURE_SKEW: Duration = Duration::from_secs(5 * 60);

/// Variables a test binary or `cargo run` always has. A process started by the
/// test harness must never read or write the developer's real cache: tests
/// that exercise the cache name their own file.
const TEST_ENVIRONMENT_KEYS: &[&str] = &[
    "CARGO_MANIFEST_DIR",
    "CARGO_BIN_EXE_aethyme",
    "AETHYME_TEST_DB_SUFFIX",
];

/// Where this process keeps accepted verdicts, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheLocation {
    Disabled,
    File(PathBuf),
}

impl CacheLocation {
    /// The per-user location: `<host cache dir>/git-probe/verdicts.json`,
    /// unless the cache is switched off or this is a test process.
    pub(crate) fn for_process() -> Self {
        let disabled_by_env = std::env::var(CACHE_ENV).is_ok_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "off" | "0" | "false" | "no"
            )
        });
        let test_process = cfg!(test)
            || TEST_ENVIRONMENT_KEYS
                .iter()
                .any(|key| std::env::var_os(key).is_some());
        if disabled_by_env || test_process || !cfg!(unix) {
            return Self::Disabled;
        }
        match crate::host_state::default_host_cache_dir() {
            Some(dir) => Self::File(dir.join(CACHE_DIRECTORY).join(CACHE_FILE)),
            None => Self::Disabled,
        }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Disabled => None,
            Self::File(path) => Some(path),
        }
    }
}

/// The metadata of one path on the way from a PATH entry to the file that runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileIdentity {
    pub path: String,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mode: u32,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
    pub ctime_sec: i64,
    pub ctime_nsec: i64,
    /// The link text, for a symlink hop.
    pub link: Option<String>,
}

/// Everything an accepted verdict is about. Equality is the whole test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProgramKey {
    pub probe_version: u32,
    pub uid: u32,
    /// The candidate as found on PATH, absolute.
    pub candidate: String,
    /// The candidate, each symlink hop, and the final file, in order.
    pub chain: Vec<FileIdentity>,
    /// State outside the file that redirects what it runs, as name/value.
    pub selectors: Vec<(String, String)>,
}

/// What the probe concluded about one key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CachedVerdict {
    Accepted,
    /// Caught decorating output or rewriting exit codes; `reason` is the
    /// operator-facing explanation, already naming the candidate.
    Rejected {
        reason: String,
    },
}

/// Why a lookup did not produce a verdict. Each is a telemetry counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissReason {
    Disabled,
    Absent,
    Expired,
    KeyMismatch,
    Invalid,
    /// The candidate could not be described (a stat failed), so nothing can
    /// be looked up or recorded for it.
    Unkeyable,
}

impl MissReason {
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Self::Disabled => "git_probe_cache_miss_disabled",
            Self::Absent => "git_probe_cache_miss_absent",
            Self::Expired => "git_probe_cache_miss_expired",
            Self::KeyMismatch => "git_probe_cache_miss_key_mismatch",
            Self::Invalid => "git_probe_cache_miss_invalid",
            Self::Unkeyable => "git_probe_cache_miss_unkeyable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lookup {
    Hit(CachedVerdict),
    Miss(MissReason),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    key: ProgramKey,
    verdict: CachedVerdict,
    recorded_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheFile {
    schema: u32,
    entries: Vec<CacheEntry>,
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn executable(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn key_for(path: &Path) -> ProgramKey {
        program_key_with(
            path,
            Some(OsStr::new("/usr/bin:/bin")),
            &SystemSelectors::default(),
        )
        .expect("key")
    }

    fn location(dir: &Path) -> CacheLocation {
        CacheLocation::File(dir.join("git-probe").join("verdicts.json"))
    }

    #[test]
    fn a_recorded_acceptance_hits_for_exactly_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "binary-ish");
        let cache = location(dir.path());
        let key = key_for(&bin);
        let now = SystemTime::now();
        assert_eq!(lookup(&cache, &key, now), Lookup::Miss(MissReason::Absent));
        record(&cache, &key, CachedVerdict::Accepted, now);
        assert_eq!(
            lookup(&cache, &key, now),
            Lookup::Hit(CachedVerdict::Accepted)
        );
        let mode = std::fs::metadata(cache.path().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the cache file is private");
    }

    #[test]
    fn replacing_the_binary_changes_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "one");
        let cache = location(dir.path());
        let now = SystemTime::now();
        record(&cache, &key_for(&bin), CachedVerdict::Accepted, now);
        // A new file at the same path: new inode (and size), so new key.
        let staged = dir.path().join("git.new");
        executable(&staged, "two two");
        std::fs::rename(&staged, &bin).unwrap();
        assert_eq!(
            lookup(&cache, &key_for(&bin), now),
            Lookup::Miss(MissReason::KeyMismatch)
        );
    }

    #[test]
    fn an_in_place_rewrite_of_the_same_size_changes_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "aaaa");
        let before = key_for(&bin);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&bin, "bbbb").unwrap();
        assert_ne!(
            before,
            key_for(&bin),
            "mtime/ctime must catch same-size rewrites"
        );
    }

    #[test]
    fn retargeting_a_symlink_hop_changes_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        executable(&one, "same");
        executable(&two, "same");
        let link = dir.path().join("git");
        std::os::unix::fs::symlink(&one, &link).unwrap();
        let before = key_for(&link);
        assert_eq!(
            before.chain.len(),
            2,
            "the hop and its target are both keyed"
        );
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&two, &link).unwrap();
        assert_ne!(before, key_for(&link));
    }

    #[test]
    fn a_different_path_winner_is_a_different_entry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();
        let first = dir.path().join("a/git");
        let second = dir.path().join("b/git");
        executable(&first, "x");
        executable(&second, "x");
        let cache = location(dir.path());
        let now = SystemTime::now();
        record(&cache, &key_for(&first), CachedVerdict::Accepted, now);
        assert_eq!(
            lookup(&cache, &key_for(&second), now),
            Lookup::Miss(MissReason::Absent),
            "another binary never borrows a verdict"
        );
    }

    #[test]
    fn every_candidate_is_keyed_on_path_and_the_loader_environment() {
        let dir = tempfile::tempdir().unwrap();
        let system = SystemSelectors::default();
        for (name, body) in [
            ("script-git", "#!/bin/sh\nexec git \"$@\"\n"),
            ("bin-git", "\x7fELF"),
        ] {
            let path = dir.path().join(name);
            executable(&path, body);
            let a = program_key_with(&path, Some(OsStr::new("/a:/b")), &system).unwrap();
            let b = program_key_with(&path, Some(OsStr::new("/b:/a")), &system).unwrap();
            assert_ne!(a, b, "{name}: a forwarder resolves through PATH");
            let preload = SystemSelectors {
                loader_env: vec![("LD_PRELOAD".into(), "/tmp/evil.so".into())],
                ..SystemSelectors::default()
            };
            let c = program_key_with(&path, Some(OsStr::new("/a:/b")), &preload).unwrap();
            assert_ne!(a, c, "{name}: a preloaded library changes what runs");
        }
    }

    #[test]
    fn uid_and_probe_version_are_part_of_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "x");
        let cache = location(dir.path());
        let now = SystemTime::now();
        let key = key_for(&bin);
        assert_eq!(key.uid, effective_uid());
        assert_eq!(key.probe_version, PROBE_VERSION);
        for other in [
            ProgramKey {
                uid: key.uid.wrapping_add(1),
                ..key.clone()
            },
            ProgramKey {
                probe_version: PROBE_VERSION + 1,
                ..key.clone()
            },
        ] {
            std::fs::remove_dir_all(dir.path().join("git-probe")).ok();
            record(&cache, &other, CachedVerdict::Accepted, now);
            assert_eq!(
                lookup(&cache, &key, now),
                Lookup::Miss(MissReason::KeyMismatch),
                "an entry for another user or an older probe proves nothing"
            );
        }
    }

    #[test]
    fn a_rejection_is_recorded_and_returned() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "x");
        let cache = location(dir.path());
        let now = SystemTime::now();
        let rejected = CachedVerdict::Rejected {
            reason: "rewrites exit codes".into(),
        };
        record(&cache, &key_for(&bin), rejected.clone(), now);
        assert_eq!(lookup(&cache, &key_for(&bin), now), Lookup::Hit(rejected));
        record(&cache, &key_for(&bin), CachedVerdict::Accepted, now);
        assert_eq!(
            lookup(&cache, &key_for(&bin), now),
            Lookup::Hit(CachedVerdict::Accepted),
            "a later probe replaces the entry either way"
        );
    }

    #[test]
    fn size_entry_and_owner_caps_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let cache = location(dir.path());
        let now = SystemTime::now();
        // More candidates than the cap: the oldest are dropped, never an
        // oversized file written.
        for index in 0..(MAX_ENTRIES + 5) {
            let bin = dir.path().join(format!("git-{index}"));
            executable(&bin, "x");
            record(
                &cache,
                &key_for(&bin),
                CachedVerdict::Accepted,
                now + Duration::from_millis(index as u64),
            );
        }
        let path = cache.path().unwrap().to_path_buf();
        let file = read_cache(&path).unwrap().unwrap();
        assert_eq!(file.entries.len(), MAX_ENTRIES);
        // An owner mismatch is refused.
        assert!(read_cache_owned_by(&path, effective_uid().wrapping_add(1)).is_err());
        // A hand-written file over the entry cap is refused.
        let mut over = file.clone();
        over.entries.push(over.entries[0].clone());
        std::fs::write(&path, serde_json::to_vec(&over).unwrap()).unwrap();
        assert!(read_cache(&path).is_err());
        // A file over the size cap is refused before parsing.
        std::fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(read_cache(&path).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_xcode_shim_is_keyed_on_its_selectors() {
        let shim = Path::new("/usr/bin/git");
        let Some(canonical) = identity_chain(shim) else {
            return;
        };
        if canonical.last().map(|identity| identity.path.as_str()) != Some("/usr/bin/git") {
            return;
        }
        let path = Some(OsStr::new("/usr/bin"));
        let base = SystemSelectors::default();
        let developer = SystemSelectors {
            developer_dir: Some("/Library/Developer/CommandLineTools".into()),
            ..SystemSelectors::default()
        };
        let xcode = SystemSelectors {
            xcode_select_link: Some("/Applications/Xcode.app/Contents/Developer".into()),
            ..SystemSelectors::default()
        };
        let keys =
            [&base, &developer, &xcode].map(|system| program_key_with(shim, path, system).unwrap());
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
        assert_ne!(keys[1], keys[2]);
    }

    #[test]
    fn expiry_and_future_dates_force_a_probe() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "x");
        let cache = location(dir.path());
        let key = key_for(&bin);
        let now = SystemTime::now();
        record(&cache, &key, CachedVerdict::Accepted, now);
        assert_eq!(
            lookup(&cache, &key, now + CACHE_TTL),
            Lookup::Miss(MissReason::Expired)
        );
        assert_eq!(
            lookup(&cache, &key, now - Duration::from_secs(3600)),
            Lookup::Miss(MissReason::Invalid)
        );
    }

    #[test]
    fn a_cache_file_with_the_wrong_mode_or_content_is_never_believed() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("git");
        executable(&bin, "x");
        let cache = location(dir.path());
        let key = key_for(&bin);
        let now = SystemTime::now();
        record(&cache, &key, CachedVerdict::Accepted, now);
        let path = cache.path().unwrap().to_path_buf();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(lookup(&cache, &key, now), Lookup::Miss(MissReason::Invalid));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            lookup(&cache, &key, now),
            Lookup::Hit(CachedVerdict::Accepted)
        );

        // A group-writable directory could have had the file swapped.
        let parent = path.parent().unwrap();
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(lookup(&cache, &key, now), Lookup::Miss(MissReason::Invalid));
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(lookup(&cache, &key, now), Lookup::Miss(MissReason::Invalid));

        // A symlink to an otherwise valid file is not the file.
        record(&cache, &key, CachedVerdict::Accepted, now);
        let real = parent.join("elsewhere.json");
        std::fs::rename(&path, &real).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        assert_eq!(lookup(&cache, &key, now), Lookup::Miss(MissReason::Invalid));
    }

    #[test]
    fn forgetting_a_candidate_drops_only_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        let first = dir.path().join("git");
        let second = dir.path().join("a/git");
        executable(&first, "x");
        executable(&second, "y");
        let cache = location(dir.path());
        let now = SystemTime::now();
        record(&cache, &key_for(&first), CachedVerdict::Accepted, now);
        record(&cache, &key_for(&second), CachedVerdict::Accepted, now);
        forget(&cache, &first);
        assert_eq!(
            lookup(&cache, &key_for(&first), now),
            Lookup::Miss(MissReason::Absent)
        );
        assert_eq!(
            lookup(&cache, &key_for(&second), now),
            Lookup::Hit(CachedVerdict::Accepted)
        );
    }

    #[test]
    fn the_test_process_never_uses_the_real_cache() {
        assert_eq!(CacheLocation::for_process(), CacheLocation::Disabled);
    }

    fn probe_shape(root: &Path, with_repo_contents: bool) {
        std::fs::create_dir(root).unwrap();
        std::fs::create_dir(root.join("empty-template")).unwrap();
        std::fs::write(root.join("empty-gitconfig"), b"").unwrap();
        std::fs::create_dir(root.join("repo")).unwrap();
        if with_repo_contents {
            std::fs::create_dir(root.join("repo/.git")).unwrap();
            std::fs::write(root.join("repo/probe.txt"), b"after\n").unwrap();
        }
    }

    #[test]
    fn the_sweep_removes_only_stale_directories_of_the_probe_shape() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        probe_shape(&root.join("aethyme-git-probe-abc123"), true);
        probe_shape(&root.join("aethyme-git-probe-partial"), false);
        std::fs::remove_dir(root.join("aethyme-git-probe-partial/repo")).unwrap();
        probe_shape(&root.join(".tmpLEGACY"), true);
        probe_shape(&root.join(".tmpEMPTYREPO"), false);
        // Same prefix, one extra entry: not a probe directory.
        probe_shape(&root.join(".tmpEXTRA"), true);
        std::fs::write(root.join(".tmpEXTRA/notes.txt"), b"keep me").unwrap();
        // Same names, wrong kind: a non-empty template.
        probe_shape(&root.join(".tmpWRONGKIND"), true);
        std::fs::write(root.join(".tmpWRONGKIND/empty-template/hook"), b"").unwrap();
        // Right names, but its repository has hooks: not a probe's `.git`.
        probe_shape(&root.join(".tmpHOOKS"), true);
        std::fs::create_dir(root.join(".tmpHOOKS/repo/.git/hooks")).unwrap();
        // Unrelated `.tmp*` directory and file.
        std::fs::create_dir(root.join(".tmpOTHER")).unwrap();
        std::fs::write(root.join(".tmpOTHER/data"), b"x").unwrap();
        std::fs::write(root.join(".tmpFILE"), b"x").unwrap();
        // A legacy directory missing one of the three entries.
        probe_shape(&root.join(".tmpMISSING"), true);
        std::fs::remove_file(root.join(".tmpMISSING/empty-gitconfig")).unwrap();
        // A symlink named like a probe directory, pointing at a probe shape.
        probe_shape(&root.join("target-shape"), true);
        std::os::unix::fs::symlink(
            root.join("target-shape"),
            root.join("aethyme-git-probe-link"),
        )
        .unwrap();

        // Young: nothing goes. Directory times cannot be set without another
        // crate, so the sweep takes `now` and the test moves the clock.
        let fresh =
            sweep_probe_directories_in(root, SystemTime::now(), STALE_PROBE_DIRECTORY_AGE, 100);
        assert_eq!(fresh, ProbeDirectorySweep::default());

        let later = SystemTime::now() + Duration::from_secs(2 * 3600);
        let sweep = sweep_probe_directories_in(root, later, STALE_PROBE_DIRECTORY_AGE, 100);
        assert_eq!(sweep.removed, 2, "{sweep:?}");
        assert_eq!(sweep.legacy_removed, 2, "{sweep:?}");
        assert_eq!(sweep.failed, 0);
        for gone in [
            "aethyme-git-probe-abc123",
            "aethyme-git-probe-partial",
            ".tmpLEGACY",
            ".tmpEMPTYREPO",
        ] {
            assert!(!root.join(gone).exists(), "{gone} should be removed");
        }
        for kept in [
            ".tmpEXTRA/notes.txt",
            ".tmpWRONGKIND/empty-template/hook",
            ".tmpOTHER/data",
            ".tmpFILE",
            ".tmpMISSING/repo",
            ".tmpHOOKS/repo/.git/hooks",
            "target-shape/repo/probe.txt",
        ] {
            assert!(root.join(kept).exists(), "{kept} must never be touched");
        }
        assert!(
            std::fs::symlink_metadata(root.join("aethyme-git-probe-link")).is_ok(),
            "a symlink is never followed or removed"
        );
    }

    #[test]
    fn the_sweep_is_bounded_per_run() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..5 {
            probe_shape(
                &temp.path().join(format!("aethyme-git-probe-{index}")),
                true,
            );
        }
        let later = SystemTime::now() + Duration::from_secs(2 * 3600);
        let sweep = sweep_probe_directories_in(temp.path(), later, STALE_PROBE_DIRECTORY_AGE, 3);
        assert_eq!(sweep.removed, 3);
        assert!(sweep.truncated);
    }
}

//! Activity evidence from a checkout's changed files.
//!
//! Editing `src/a/b/c.rs` touches neither `src/` nor the checkout root, and
//! the Git index only changes on `add` or a status refresh, so directory and
//! index modification times miss deep edits. This module runs one
//! `git --no-optional-locks status --porcelain=v1 -z --untracked-files=all`
//! (ignored files left out; every file of a new untracked directory listed,
//! so a deep edit inside one is seen; `--no-optional-locks` so the probe
//! itself never rewrites the index),
//! bounded by time and by a cap on the paths it examines, and reads the
//! modification time of each modified or untracked path and of its parent
//! directory. The newest of them is the evidence.
//!
//! When the status call does not finish in time, fails, or the cap is
//! reached before any evidence, the result says so (`complete: false`) and
//! callers fall back to their previous evidence, counting the fallback.

use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod look_counters;
mod probe_memory;
mod recent;
mod status_probe;
mod timeouts;
mod verdict_telemetry;

use look_counters::count_look;
pub(crate) use look_counters::note_index_head_decides;
pub(crate) use look_counters::note_look;
pub(crate) use look_counters::note_look_avoided;
use probe_memory::mtime_ms;
pub(crate) use probe_memory::probed_just_before;
use probe_memory::remember_probe;
pub(crate) use recent::recent_mtime_walk;
pub(crate) use recent::recent_status_activity;
#[cfg(test)]
pub(crate) use status_probe::changed_paths;
pub(crate) use status_probe::status_activity;
pub(crate) use timeouts::idle_strip_status_budget;
pub(crate) use timeouts::remember_timeout;
use timeouts::timed_out_before;
pub(crate) use verdict_telemetry::note_close_verdict;
use verdict_telemetry::note_probe_changed_verdict;
pub(crate) use verdict_telemetry::note_recent_verdict;

/// The longest the status call may take for a caller with no budget of its
/// own (the status and cleanup readers).
pub(crate) const STATUS_ACTIVITY_BUDGET: Duration = Duration::from_secs(2);

/// The longest the idle strip's status look may take, when its checkout
/// budget leaves room for it and for the walk that follows a timeout.
pub(crate) const IDLE_STRIP_STATUS_BUDGET_MAX: Duration = Duration::from_secs(8);

/// What the idle strip keeps back for the modification-time walk (see
/// [`MTIME_WALK_BUDGET`]) when it sizes its status look.
pub(crate) const IDLE_STRIP_WALK_RESERVE: Duration = MTIME_WALK_BUDGET;

/// Changed paths examined at most.
pub(crate) const STATUS_ACTIVITY_PATH_CAP: usize = 2_000;

/// Status output read at most.
const STATUS_ACTIVITY_MAX_BYTES: usize = 4 * 1024 * 1024;

/// What the changed files say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StatusActivity {
    /// The newest modification time (ms since the epoch) among the changed
    /// paths and their parent directories, if any was read.
    pub newest_ms: Option<i64>,
    /// Every changed path was examined.
    pub complete: bool,
    pub paths_examined: usize,
    /// `git status` ran out of its time, now or earlier in this process.
    pub timed_out: bool,
}

/// What one look at a checkout's activity read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WorktreeActivity {
    /// Newest of the Git index and HEAD.
    pub metadata_ms: i64,
    pub status: StatusActivity,
}

/// How long after a probe a Git call on the same checkout counts as right
/// after it.
const PROBED_JUST_BEFORE: Duration = Duration::from_secs(30);

thread_local! {
    /// The checkout this thread last ran the probe's `git status` in, when
    /// that ended and whether it ran out of time.
    static LAST_PROBE: std::cell::RefCell<Option<(PathBuf, Instant, bool)>> =
        const { std::cell::RefCell::new(None) };
}

/// Checkouts whose status call ran out of time in this process. A process
/// is one command or one worker run, so a checkout is asked again by the
/// next one.
static TIMED_OUT: std::sync::Mutex<Option<std::collections::BTreeSet<PathBuf>>> =
    std::sync::Mutex::new(None);

/// The idle strip's one look, in [`note_look`] and its siblings.
pub(crate) const IDLE_STRIP_LOOK: &str = "idle_strip";

/// What the changed-file probe concluded for the idle strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatusVerdict {
    /// `Some(true)`: activity at or after the time asked; `Some(false)`:
    /// every changed path was examined and none; `None`: could not tell.
    pub activity: Option<bool>,
    /// The `git status` call ran out of its time (now or earlier in this
    /// process), as opposed to failing or reaching its cap.
    pub timed_out: bool,
}

/// The longest the modification-time walk may take.
pub(crate) const MTIME_WALK_BUDGET: Duration = Duration::from_secs(5);

/// Entries the walk reads at most.
pub(crate) const MTIME_WALK_ENTRIES: usize = 200_000;

#[cfg(test)]
thread_local! {
    /// Makes the changed-file probe report that `git status` did not finish.
    pub(crate) static STATUS_UNAVAILABLE_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// How the walk recognises a dependency directory the checkout's ignore
/// rules hide: `candidate` (a cheap test on a directory's name and path)
/// picks the directories worth asking about, and `ignored` answers for all
/// the ones the walk has found so far in a single call (one `git
/// check-ignore` per wave, not one per directory), as many answers as paths.
pub(crate) struct DependencyRoots<'a> {
    pub candidate: &'a dyn Fn(&Path, &str) -> bool,
    pub ignored: &'a dyn Fn(&[PathBuf]) -> Vec<bool>,
}

/// Date every file and directory under `dir` (not `.git`) to `then`, so a
/// fixture's changed files read as old as its Git metadata.
#[cfg(test)]
pub(crate) fn age_tree_for_test(dir: &Path, then: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            age_tree_for_test(&path, then);
        }
        if !kind.is_symlink()
            && let Ok(file) = std::fs::File::open(&path)
        {
            crate::warn_unrecorded("age a fixture file", file.set_modified(then));
        }
    }
    if let Ok(file) = std::fs::File::open(dir) {
        crate::warn_unrecorded("age a fixture directory", file.set_modified(then));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checkout whose status call ran out of time is not waited on again
    /// by the same process: the answer is the timeout's, at once.
    #[test]
    fn a_checkout_that_timed_out_is_answered_from_memory() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("checkout");
        std::fs::create_dir_all(&worktree).unwrap();
        assert!(!timed_out_before(&worktree));
        remember_timeout(&worktree);
        assert!(timed_out_before(&worktree));
        assert!(!timed_out_before(&dir.path().join("other")));

        let recorder = crate::phase_telemetry::Recorder::default();
        let activity = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            status_activity(&worktree, STATUS_ACTIVITY_BUDGET, STATUS_ACTIVITY_PATH_CAP)
        };

        assert_eq!(
            activity,
            StatusActivity {
                timed_out: true,
                ..StatusActivity::default()
            }
        );
        // Answered from memory: no `git status` ran just before.
        assert_eq!(probed_just_before(&worktree), "no_probe");
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("worktree_status_activity_unavailable_remembered"),
            Some(&1),
            "{counts:?}"
        );
        assert!(!counts.contains_key("subprocess_git"), "{counts:?}");
    }

    /// A user's `core.fsmonitor` hook is not run by the activity look, so no
    /// monitor starts per checkout. Mutation caught: the pin removed (the
    /// hook runs and leaves its marker).
    #[cfg(unix)]
    #[test]
    fn the_activity_look_does_not_run_a_configured_fsmonitor() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("checkout");
        std::fs::create_dir_all(&worktree).unwrap();
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("GIT_") {
                    command.env_remove(key);
                }
            }
            let output = command.args(args).current_dir(&worktree).output().unwrap();
            assert!(output.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        let marker = dir.path().join("fsmonitor-ran");
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch '{}'\nprintf '\\0'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(&["config", "core.fsmonitor", &hook.to_string_lossy()]);
        std::fs::write(worktree.join("file"), "x\n").unwrap();
        let activity = status_activity(&worktree, STATUS_ACTIVITY_BUDGET, STATUS_ACTIVITY_PATH_CAP);
        assert!(!activity.timed_out);
        assert!(!marker.exists(), "the fsmonitor hook ran");
    }

    /// A completed probe is one `worktree_status_activity` occurrence, not two:
    /// the span counts and times it. Mutation caught: an `add` of the same name
    /// beside the span.
    #[cfg(unix)]
    #[test]
    fn a_completed_probe_is_counted_once() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("checkout");
        std::fs::create_dir_all(&worktree).unwrap();
        let mut command = std::process::Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command
            .args(["init", "-q", "-b", "main"])
            .current_dir(&worktree)
            .output()
            .unwrap();
        assert!(output.status.success());
        std::fs::write(worktree.join("file"), "x\n").unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let activity = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            status_activity(&worktree, STATUS_ACTIVITY_BUDGET, STATUS_ACTIVITY_PATH_CAP)
        };
        assert!(!activity.timed_out);
        assert_eq!(activity.paths_examined, 1);
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("worktree_status_activity"),
            Some(&1),
            "{counts:?}"
        );
    }

    /// What decided a look is recorded once, under its name. Mutations
    /// caught: counting a verdict other evidence outranks or a session its own
    /// age keeps, counting a capped probe as a complete one, and holding the
    /// upper bound to the other evidence or to the verdict.
    #[test]
    fn the_evidence_that_decided_a_look_is_counted() {
        let recorder = crate::phase_telemetry::Recorder::default();
        let look = |name: &str, metadata_ms, changed_ms, complete, other_ms, since: i64| {
            let activity = WorktreeActivity {
                metadata_ms,
                status: StatusActivity {
                    newest_ms: changed_ms,
                    complete,
                    ..StatusActivity::default()
                },
            };
            note_recent_verdict(name, &activity, 7, other_ms, |ms| ms >= since);
        };
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            look("index", 10, Some(20), true, 0, 10);
            look("probe", 5, Some(20), true, 0, 10);
            look("outranked", 5, Some(20), true, 15, 10);
            look("capped", 5, Some(20), false, 0, 10);
            look("old", 5, Some(6), true, 0, 10);
            look("young", 10, Some(20), true, 0, 0);
            note_look("landed_first", Duration::ZERO, false);
            note_look("landed_close", Duration::ZERO, true);
        }
        let attached = recorder.attachments();
        let keys = |name: &str| {
            attached[name]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(keys("worktree_activity_index_head_decides"), ["index"]);
        assert_eq!(keys("worktree_activity_probe_changed_verdict"), ["probe"]);
        assert_eq!(
            keys("worktree_activity_capped_probe_changed_verdict"),
            ["capped"]
        );
        // Every probe newer than the index, HEAD and the session's activity,
        // whatever was decided; not "old" (6, the session was active at 7).
        assert_eq!(
            keys("worktree_activity_probe_newest"),
            ["capped", "index", "outranked", "probe", "young"]
        );
        assert_eq!(
            keys("worktree_activity_look"),
            ["landed_close", "landed_first"]
        );
        assert_eq!(keys("worktree_activity_look_timed_out"), ["landed_close"]);
    }

    /// The last look compares with `!=` and tells a changed checkout from
    /// two probes that did not answer alike. Mutations caught: comparing with
    /// `>`, counting an equal time, counting a probe that stopped answering
    /// as a change, and taking a moved index for one.
    #[test]
    fn the_last_look_tells_a_change_from_a_probe_that_answered_differently() {
        let at = |metadata_ms, newest_ms, complete| WorktreeActivity {
            metadata_ms,
            status: StatusActivity {
                newest_ms,
                complete,
                ..StatusActivity::default()
            },
        };
        let seen = |claimed: WorktreeActivity, now: WorktreeActivity| {
            let recorder = crate::phase_telemetry::Recorder::default();
            {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                note_close_verdict("landed_close", &claimed, &now);
            }
            recorder
                .attachments()
                .into_keys()
                .filter(|name| name != "worktree_activity_probe_newest")
                .collect::<Vec<_>>()
        };
        let index = ["worktree_activity_index_head_decides"];
        let changed = ["worktree_activity_probe_changed_verdict"];
        let differs = ["worktree_activity_probe_answer_differs"];
        assert!(seen(at(5, Some(8), true), at(5, Some(8), true)).is_empty());
        assert!(seen(at(5, None, false), at(5, Some(4), true)).is_empty());
        assert_eq!(seen(at(5, Some(8), true), at(9, Some(8), true)), index);
        assert_eq!(seen(at(5, None, true), at(4, None, true)), index);
        assert_eq!(seen(at(5, Some(8), true), at(5, Some(9), true)), changed);
        assert_eq!(seen(at(5, Some(8), true), at(5, Some(7), true)), changed);
        assert_eq!(seen(at(5, Some(8), true), at(5, None, true)), changed);
        assert_eq!(seen(at(5, Some(8), true), at(5, None, false)), differs);
        assert_eq!(seen(at(5, None, false), at(5, Some(8), true)), differs);
        assert_eq!(seen(at(5, Some(8), false), at(5, Some(9), true)), differs);
    }

    #[test]
    fn porcelain_entries_yield_changed_paths_and_skip_rename_sources() {
        let out = b" M src/a/b/c.rs\0R  new.rs\0old.rs\0?? notes/\0D  gone.txt\0";
        assert_eq!(
            changed_paths(out),
            ["src/a/b/c.rs", "new.rs", "notes", "gone.txt"]
                .iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        );
        // A path that is not UTF-8 is kept, byte for byte.
        let odd = b"?? caf\xe9.txt\0";
        assert_eq!(
            changed_paths(odd),
            vec![PathBuf::from(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"))]
        );
    }

    /// A deep edit (no directory above it changes) is activity; with the
    /// files old again it is not; the cap leaves the answer to the caller.
    #[test]
    fn a_deep_edit_is_recent_activity() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        let git = |args: &[&str]| {
            assert!(
                crate::git::git_command()
                    .args(args)
                    .current_dir(worktree)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(worktree.join("src/a/b")).unwrap();
        std::fs::write(worktree.join("src/a/b/c.rs"), "one\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "init",
        ]);
        let old = SystemTime::now() - Duration::from_secs(10 * 3_600);
        let since = SystemTime::now() - Duration::from_secs(4 * 3_600);
        let set = |path: &Path, when: SystemTime| {
            std::fs::File::open(path)
                .unwrap()
                .set_modified(when)
                .unwrap();
        };
        // Clean checkout: nothing changed, so nothing says active.
        assert_eq!(
            recent_status_activity(worktree, since, STATUS_ACTIVITY_BUDGET).activity,
            Some(false)
        );
        assert_eq!(probed_just_before(worktree), "after_probe");
        // The broker writing its own runtime files is not activity.
        std::fs::create_dir_all(worktree.join(".aethyme/run")).unwrap();
        std::fs::write(worktree.join(".aethyme/run/state.json"), "{}\n").unwrap();
        std::fs::write(worktree.join(".aethyme/broker.db-wal"), "wal\n").unwrap();
        assert_eq!(
            recent_status_activity(worktree, since, STATUS_ACTIVITY_BUDGET).activity,
            Some(false)
        );
        std::fs::write(worktree.join("src/a/b/c.rs"), "two\n").unwrap();
        set(&worktree.join("src/a/b"), old);
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            assert_eq!(
                recent_status_activity(worktree, since, STATUS_ACTIVITY_BUDGET).activity,
                Some(true)
            );
        }
        let attached = recorder.attachments();
        for name in [
            "worktree_activity_look",
            "worktree_activity_probe_newest",
            "worktree_activity_probe_changed_verdict",
        ] {
            assert_eq!(attached[name][IDLE_STRIP_LOOK]["count"], 1, "{name}");
        }
        set(&worktree.join("src/a/b/c.rs"), old);
        assert_eq!(
            recent_status_activity(worktree, since, STATUS_ACTIVITY_BUDGET).activity,
            Some(false)
        );
        // A deep edit inside a new untracked directory is seen too.
        std::fs::create_dir_all(worktree.join("fresh/x/y")).unwrap();
        std::fs::write(worktree.join("fresh/x/y/z.rs"), "new\n").unwrap();
        for dir in ["fresh/x/y", "fresh/x", "fresh", ""] {
            set(&worktree.join(dir), old);
        }
        assert_eq!(
            recent_status_activity(worktree, since, STATUS_ACTIVITY_BUDGET).activity,
            Some(true)
        );
        set(&worktree.join("fresh/x/y/z.rs"), old);
        // Over the cap without evidence: the caller decides.
        let capped = status_activity(worktree, STATUS_ACTIVITY_BUDGET, 0);
        assert!(!capped.complete);
        assert_eq!(capped.newest_ms, None);
    }

    /// The fallback walk finds a deep recent file, proves an old checkout
    /// idle, leaves the skipped trees out, and gives up at its cap.
    #[test]
    fn the_mtime_walk_finds_recent_files_and_fails_closed_at_its_cap() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        std::fs::create_dir_all(worktree.join("src/a/b")).unwrap();
        std::fs::write(worktree.join("src/a/b/c.rs"), "x\n").unwrap();
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::create_dir_all(worktree.join("src/codegen/target")).unwrap();
        std::fs::write(worktree.join("src/codegen/target/mod.rs"), "x\n").unwrap();
        std::fs::create_dir_all(worktree.join(".aethyme/run")).unwrap();
        std::fs::write(worktree.join(".aethyme/run/state.json"), "{}\n").unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n",
        )
        .unwrap();
        let old = SystemTime::now() - Duration::from_secs(10 * 3_600);
        let since = SystemTime::now() - Duration::from_secs(4 * 3_600);
        // Only the real install is regenerable (its marker), never a
        // source directory that happens to share a catalogued name.
        let regenerable = |path: &Path, name: &str| {
            name == "node_modules" && path.join(".modules.yaml").is_file()
        };
        std::fs::write(worktree.join("node_modules/.modules.yaml"), "x\n").unwrap();
        let far = || Instant::now() + MTIME_WALK_BUDGET;
        let touch = |path: &str| {
            std::fs::File::open(worktree.join(path))
                .unwrap()
                .set_modified(SystemTime::now())
                .unwrap();
        };
        let dependency_root = DependencyRoots {
            candidate: &|_: &Path, _: &str| false,
            ignored: &|paths: &[PathBuf]| vec![false; paths.len()],
        };
        let walk = |deadline: Instant, cap: usize| {
            recent_mtime_walk(
                worktree,
                since,
                deadline,
                cap,
                &regenerable,
                &dependency_root,
            )
        };
        age_tree_for_test(worktree, old);
        // The regenerable tree and the broker's runtime files do not count.
        touch("node_modules/dep/index.js");
        touch(".aethyme/run/state.json");
        assert_eq!(walk(far(), MTIME_WALK_ENTRIES), Some(false));
        // A tracked source directory named like a regenerable one does.
        touch("src/codegen/target/mod.rs");
        assert_eq!(walk(far(), MTIME_WALK_ENTRIES), Some(true));
        age_tree_for_test(worktree, old);
        touch("node_modules/dep/index.js");
        touch(".aethyme/prepare.toml");
        assert_eq!(
            walk(far(), MTIME_WALK_ENTRIES),
            Some(true),
            "the broker's config is work"
        );
        age_tree_for_test(worktree, old);
        touch("node_modules/dep/index.js");
        touch("src/a/b/c.rs");
        assert_eq!(walk(far(), MTIME_WALK_ENTRIES), Some(true));
        // Its cap and its deadline fail closed.
        assert_eq!(walk(far(), 1), None);
        assert_eq!(walk(Instant::now(), MTIME_WALK_ENTRIES), None);
    }

    /// An ignored dependency directory without a witness is not walked (its
    /// 100 000 entries ran the walk out of time), yet its own time still
    /// counts, and an unignored directory of the same name is walked.
    #[test]
    fn the_mtime_walk_skips_unwitnessed_dependency_roots_but_reads_their_time() {
        let root = tempfile::tempdir().unwrap();
        let worktree = root.path();
        std::fs::create_dir_all(worktree.join("apps/web/node_modules/dep")).unwrap();
        std::fs::write(worktree.join("apps/web/node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::create_dir_all(worktree.join("src/node_modules")).unwrap();
        std::fs::write(worktree.join("src/node_modules/mod.js"), "x\n").unwrap();
        let old = SystemTime::now() - Duration::from_secs(10 * 3_600);
        let since = SystemTime::now() - Duration::from_secs(4 * 3_600);
        let never = |_: &Path, _: &str| false;
        let ignored_only_apps = |path: &Path, name: &str| {
            name == "node_modules" && path.starts_with(worktree.join("apps"))
        };
        let far = || Instant::now() + MTIME_WALK_BUDGET;
        let touch = |path: &str| {
            std::fs::File::open(worktree.join(path))
                .unwrap()
                .set_modified(SystemTime::now())
                .unwrap();
        };
        let batches = std::cell::Cell::new(0_usize);
        let walk = |dependency: &dyn Fn(&Path, &str) -> bool, cap: usize| {
            let ignored = |paths: &[PathBuf]| {
                batches.set(batches.get() + 1);
                paths
                    .iter()
                    .map(|path| {
                        dependency(path, path.file_name().and_then(|n| n.to_str()).unwrap())
                    })
                    .collect()
            };
            recent_mtime_walk(
                worktree,
                since,
                far(),
                cap,
                &never,
                &DependencyRoots {
                    candidate: &|_: &Path, name: &str| name == "node_modules",
                    ignored: &ignored,
                },
            )
        };
        age_tree_for_test(worktree, old);
        touch("apps/web/node_modules/dep/index.js");
        // Skipped: the recent file inside is not seen, and the entries it
        // holds do not count against the cap (the walk finishes at 6).
        assert_eq!(walk(&ignored_only_apps, 6), Some(false));
        // Both `node_modules` directories were asked about together.
        assert_eq!(batches.get(), 1);
        // Not skipped when nothing says it is an ignored dependency root.
        assert_eq!(walk(&never, MTIME_WALK_ENTRIES), Some(true));
        // The root's own time is evidence even when its contents are skipped.
        age_tree_for_test(worktree, old);
        touch("apps/web/node_modules");
        assert_eq!(walk(&ignored_only_apps, MTIME_WALK_ENTRIES), Some(true));
        // An unignored directory of the same name is walked.
        age_tree_for_test(worktree, old);
        touch("src/node_modules/mod.js");
        assert_eq!(walk(&ignored_only_apps, MTIME_WALK_ENTRIES), Some(true));
    }
}

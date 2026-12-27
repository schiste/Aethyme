//! One host-wide watcher that lets a command reuse a worktree's changed-path
//! answer while nothing in that worktree changed.
//!
//! A lease scan asks Git two questions per active session (`git diff
//! --name-only <base>` and `git ls-files --others`). On a 373-session
//! repository that was about 330 ms per active session on every `agents`
//! call (2026-11-12). Most of those worktrees had not changed since the
//! previous command asked.
//!
//! The watcher never answers the question itself. Git stays the only source
//! of the answer, so ignore rules, renames and staged changes keep Git's
//! meaning. The watcher publishes one counter per worktree that moves when the
//! file system reports a change under it that could outdate a stored answer
//! (see the claim rule below). A command that scans a
//! worktree stores Git's answer beside the counter it read *before* the scan;
//! a later command reuses the answer only while the counter, the index file
//! and the baseline commit are all the same and the watcher has been alive
//! throughout.
//!
//! - **One watcher per host user.** It runs inside the host supervisor
//!   (`aethyme env supervise`), holds `watch.lock` exclusively for its whole
//!   life, and watches every worktree commands have asked about.
//! - **Fail open.** No watcher, an unreadable file, a lost file-system event
//!   or any mismatch means "unknown", and the command asks Git as before.
//!   File events on an external volume do get dropped under bursts (8 of 5,000
//!   in one probe on 2026-11-12), but the system flags the loss, and a flagged
//!   loss counts as a change to every worktree that stream watches.
//! - **One stream per worktree where streams are cheap.** A flagged loss
//!   covers every directory of the stream that lost events, and restarting a
//!   shared stream to add a worktree loses events for all of them. With one
//!   shared stream, a few worktrees installing dependencies made every other
//!   worktree look changed: on the busiest repository on 2026-11-19 the
//!   watcher counted 29 losses a second and more of them than rounds, and
//!   `agents` reused 970 of 10,184 answers in a day. On macOS each worktree
//!   therefore gets its own stream, so a loss, an error or a watch-set change
//!   outdates only the worktree it concerns (one process held 797 streams in
//!   a probe). At most [`OWN_STREAM_CAP`] worktrees get one, the most
//!   recently asked about first; the rest, and any whose own stream does not
//!   start, share one stream, whose losses outdate only the worktrees on it.
//!   Elsewhere a stream costs a per-user inotify instance, which other
//!   programs need too, so every worktree is on the shared stream. A worktree
//!   whose watch starts nowhere is retried after a delay that doubles from
//!   [`RETRY_FIRST`] to [`RETRY_MAX`].
//! - **No event filtering.** Every non-read event counts, including build
//!   output and the Git directory: ignore rules (`.gitignore`, `info/exclude`,
//!   `core.excludesFile`) decide what `ls-files --others --exclude-standard`
//!   reports, and the watcher does not re-derive them. The claim rule makes
//!   those events cheap instead.
//! - **Bounded staleness, read-only commands only.** A counter is published up
//!   to [`COALESCE`] after the file system reports the change, so a reused
//!   answer can be that much older than a fresh one. Only commands that call
//!   [`allow_reuse_for_this_command`] reuse answers; anything that decides
//!   whether work may land keeps asking Git.
//! - **Publish only what a reader could act on.** A command that is about to
//!   ask Git first writes a *claim*: the counter it observed. The watcher moves
//!   a published counter only when a change arrives and a claim names that
//!   counter. Without a claim no answer can be stored against the counter, and
//!   a command that claims it later runs Git after the change, so its answer
//!   already includes the change. A build writing thousands of files while
//!   nobody asks therefore costs no writes at all (2026-11-16: the busiest
//!   machine dirtied 34 GB in under an hour republishing counters).
//! - **Bounded loop.** After the first event of a burst the watcher keeps
//!   draining for [`COALESCE`] before it acts, so it runs at most
//!   `1 / COALESCE` rounds a second and writes each counter at most once per
//!   round.
//! - **Status.** The watcher writes `status.json` in the watch directory at
//!   most once every [`STATUS_EVERY`]: events received and coalesced, rounds,
//!   reviews, counters written and skipped by reason, and the watched
//!   worktrees.

use crate::git::{GitError, GitRepo};
#[cfg(unix)]
pub use imp::WorktreeWatchService;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

mod counting;
#[cfg(not(unix))]
#[path = "worktree_watch/unsupported/mod.rs"]
mod imp;
#[cfg(unix)]
mod imp;
mod queries;
mod switches;

use counting::count;
pub(crate) use queries::changed_files;
pub(crate) use queries::changed_files_for_peer;
#[cfg(test)]
pub(crate) use queries::changed_files_in;
pub(crate) use switches::allow_reuse_for_this_command;
pub(crate) use switches::directory;

/// Directory under the host state directory. The suffix is the on-disk
/// protocol version: a different layout must use a different directory, so
/// two binaries never read each other's files.
///
/// v2 added claims: a v2 watcher skips a change when no claim names the
/// published counter, and a v1 command stores answers without claiming, so a
/// v1 command must never store answers where a v2 watcher publishes.
const DIRECTORY: &str = "worktree-watch-v2";

#[cfg_attr(not(unix), allow(dead_code))]
const LOCK: &str = "watch.lock";

/// Held by the watcher only once its epoch is published; see `run`.
#[cfg_attr(not(unix), allow(dead_code))]
const READY: &str = "ready.lock";

#[cfg_attr(not(unix), allow(dead_code))]
const EPOCH: &str = "epoch";

#[cfg_attr(not(unix), allow(dead_code))]
const WANTED: &str = "wanted";

#[cfg_attr(not(unix), allow(dead_code))]
const SEEN: &str = "seen";

#[cfg_attr(not(unix), allow(dead_code))]
const ANSWERS: &str = "answers";

/// `claims/<key>.<epoch>.<counter>`: an empty file saying a command observed
/// that counter and is about to ask Git.
#[cfg_attr(not(unix), allow(dead_code))]
const CLAIMS: &str = "claims";

#[cfg_attr(not(unix), allow(dead_code))]
const STATUS: &str = "status.json";

/// How long the watcher waits for an event before it retries counters it
/// could not write.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const FLUSH_EVERY: Duration = Duration::from_millis(100);

/// After the first event of a burst, how long the watcher keeps draining
/// events before it acts. It bounds the watcher to `1 / COALESCE` rounds a
/// second, and so every counter to that many writes a second.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const COALESCE: Duration = Duration::from_millis(50);

/// How often the watcher rewrites `status.json`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const STATUS_EVERY: Duration = Duration::from_secs(60);

/// A temporary file this old was left by a process that died mid-write.
#[cfg_attr(not(unix), allow(dead_code))]
const STALE_TEMPORARY: Duration = Duration::from_secs(60);

/// A stored answer older than this is asked again, whatever the counter says.
/// The counter, index and baseline prove that an answer still holds; this only
/// bounds the harm of a change the system neither reported nor flagged as lost.
#[cfg_attr(not(unix), allow(dead_code))]
const ANSWER_MAX_AGE: Duration = Duration::from_secs(3600);

/// A worktree nobody asked about for this long is no longer watched. At least
/// [`ANSWER_MAX_AGE`]: an unwatched worktree has no counter, so its stored
/// answer is lost whatever its age.
#[cfg_attr(not(unix), allow(dead_code))]
const WANTED_KEEP: Duration = Duration::from_secs(2 * 3600);

const _: () = assert!(WANTED_KEEP.as_secs() >= ANSWER_MAX_AGE.as_secs());

/// The supervisor stays up while some worktree was asked about this recently.
#[cfg_attr(not(unix), allow(dead_code))]
const WANTED_ACTIVE: Duration = Duration::from_secs(600);

/// A command refreshes its interest in a worktree at most this often.
#[cfg_attr(not(unix), allow(dead_code))]
const WANTED_REFRESH: Duration = Duration::from_secs(60);

/// How many worktrees get their own file-system stream; the rest share one.
/// See the module documentation. On macOS an own stream is one idle thread
/// (2 MiB of stack reserved, a few pages touched), a run loop and an
/// fseventsd client reached over Mach ports, no file descriptor. 128 bounds
/// the cost at 128 threads; the busiest repository asks about 69-72 worktrees
/// in half an hour. Past the cap the least recently asked about share one.
#[cfg_attr(not(unix), allow(dead_code))]
const OWN_STREAM_CAP: usize = if cfg!(target_os = "macos") { 128 } else { 0 };

/// The first wait before a worktree whose watch did not start is tried again.
#[cfg_attr(not(unix), allow(dead_code))]
const RETRY_FIRST: Duration = Duration::from_secs(1);

/// The longest wait between attempts to watch one worktree.
#[cfg_attr(not(unix), allow(dead_code))]
const RETRY_MAX: Duration = Duration::from_secs(240);

/// Set `AETHYME_WORKTREE_WATCH=off` to always ask Git.
const SWITCH_ENV: &str = "AETHYME_WORKTREE_WATCH";

static REUSE_ALLOWED: AtomicBool = AtomicBool::new(false);

/// Where an answer came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) enum Source {
    /// Git was asked.
    Git,
    /// The stored answer was reused.
    Reused,
}

/// Why a stored answer could not be reused, so Git was asked. Each reason is
/// counted as its own phase, `changed_files_miss_<reason>`, so a low reuse
/// rate can be attributed from the metrics log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) enum Miss {
    /// This platform has no watcher.
    #[cfg_attr(unix, allow(dead_code))]
    Unsupported,
    /// The baseline is a name such as `HEAD`, not a commit id.
    SymbolicBase,
    /// The worktree path could not be resolved.
    WorktreeUnreadable,
    /// No watcher holds `ready.lock`.
    NoWatcher,
    /// The watcher has published no counter for this worktree in its epoch.
    NoCounter,
    /// The worktree's index file could not be read.
    IndexUnreadable,
    /// No readable answer is stored for this worktree.
    NoAnswer,
    /// A change arrived after the stored answer's command claimed its counter.
    CounterMoved,
    /// The stored answer was computed against another baseline.
    BaseChanged,
    /// The index file changed since the stored answer.
    IndexChanged,
    /// The stored answer is older than its maximum age.
    AnswerExpired,
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::Arc;
    use std::time::Instant;

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .expect("git runs");
        assert!(status.status.success(), "git {args:?} failed");
    }

    struct Fixture {
        _holder: tempfile::TempDir,
        directory: PathBuf,
        checkout: GitRepo,
        base: String,
        stop: Arc<AtomicBool>,
        watcher: Option<std::thread::JoinHandle<()>>,
        stats: Arc<imp::Stats>,
    }

    impl Fixture {
        fn new() -> Self {
            let holder = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(holder.path()).unwrap();
            let repository = root.join("repository");
            std::fs::create_dir_all(&repository).unwrap();
            git(&repository, &["init", "-q", "-b", "main"]);
            std::fs::write(repository.join("tracked.txt"), "one\n").unwrap();
            git(&repository, &["add", "tracked.txt"]);
            git(&repository, &["commit", "-q", "-m", "first"]);
            let head = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&repository)
                .output()
                .unwrap();
            Self {
                directory: root.join("watch"),
                checkout: GitRepo::discover(&repository).unwrap(),
                base: String::from_utf8(head.stdout).unwrap().trim().to_string(),
                stop: Arc::new(AtomicBool::new(false)),
                watcher: None,
                stats: Arc::new(imp::Stats::default()),
                _holder: holder,
            }
        }

        fn start_watcher(&mut self) {
            self.start_watcher_with(OWN_STREAM_CAP);
        }

        fn start_watcher_with(&mut self, own_stream_cap: usize) {
            let directory = self.directory.clone();
            let stop = Arc::clone(&self.stop);
            let stats = Arc::clone(&self.stats);
            self.stop.store(false, Ordering::Relaxed);
            self.watcher = Some(std::thread::spawn(move || {
                imp::run_with(&directory, &stop, stats, own_stream_cap).unwrap();
            }));
        }

        fn stop_watcher(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(watcher) = self.watcher.take() {
                watcher.join().unwrap();
            }
        }

        fn ask(&self) -> (Vec<String>, Source) {
            changed_files_in(&self.directory, &self.checkout, &self.base).unwrap()
        }

        /// What the watcher has published, for a failure message.
        fn published(&self) -> Vec<String> {
            let mut lines = vec![format!(
                "epoch={:?}",
                std::fs::read_to_string(self.directory.join(EPOCH)).ok()
            )];
            for name in [WANTED, SEEN, ANSWERS] {
                let entries = std::fs::read_dir(self.directory.join(name))
                    .map(|entries| entries.flatten().collect::<Vec<_>>())
                    .unwrap_or_default();
                for entry in entries {
                    lines.push(format!(
                        "{name}/{}={:?}",
                        entry.file_name().to_string_lossy(),
                        std::fs::read_to_string(entry.path())
                            .ok()
                            .map(|text| text.chars().take(120).collect::<String>())
                    ));
                }
            }
            lines
        }

        /// Ask until the answer comes from `source`, for at most ten seconds.
        fn ask_until(&self, source: Source) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let (files, came_from) = self.ask();
                if came_from == source {
                    return files;
                }
                assert!(
                    Instant::now() < deadline,
                    "no answer from {source:?} within ten seconds; published counters: {:?}",
                    self.published()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(watcher) = self.watcher.take() {
                let _ = watcher.join();
            }
        }
    }

    #[test]
    fn without_a_watcher_every_answer_comes_from_git() {
        let fixture = Fixture::new();
        for _ in 0..3 {
            let (files, source) = fixture.ask();
            assert_eq!(source, Source::Git);
            assert!(files.is_empty());
        }
    }

    #[test]
    fn an_unchanged_worktree_is_answered_without_git_and_a_change_asks_again() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        // The first questions register the worktree; once it is watched, an
        // answer is stored and then reused.
        assert!(fixture.ask_until(Source::Reused).is_empty());

        // A new untracked file must be reported, never hidden by the old answer.
        std::fs::write(fixture.checkout.root().join("new.txt"), "x\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (files, _) = fixture.ask();
            if files == ["new.txt"] {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the new file was never reported: {files:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(fixture.ask_until(Source::Reused), ["new.txt"]);

        // An edit to a tracked file is reported too.
        std::fs::write(fixture.checkout.root().join("tracked.txt"), "two\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (files, _) = fixture.ask();
            if files == ["new.txt", "tracked.txt"] {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the edit was never reported: {files:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// What a peer scan reuses is exactly what Git answers now, for an
    /// unchanged worktree and after a change: the overlap reports a submit
    /// builds from peers' changed paths are the same either way.
    #[test]
    fn a_remembered_answer_equals_a_fresh_one() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        std::fs::write(fixture.checkout.root().join("peer-work.txt"), "x\n").unwrap();
        let remembered = fixture.ask_until(Source::Reused);
        assert_eq!(
            remembered,
            fixture.checkout.changed_files(&fixture.base).unwrap(),
            "unchanged worktree"
        );
        std::fs::write(fixture.checkout.root().join("tracked.txt"), "changed\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (files, _) = fixture.ask();
            if files == fixture.checkout.changed_files(&fixture.base).unwrap()
                && files.contains(&"tracked.txt".to_string())
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the change was never answered: {files:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let remembered = fixture.ask_until(Source::Reused);
        assert_eq!(
            remembered,
            fixture.checkout.changed_files(&fixture.base).unwrap(),
            "after a change"
        );
    }

    #[test]
    fn an_index_only_change_is_never_answered_from_the_old_answer() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        assert!(fixture.ask_until(Source::Reused).is_empty());
        // Removing a file from the index leaves the worktree's files alone.
        git(
            fixture.checkout.root(),
            &["rm", "-q", "--cached", "tracked.txt"],
        );
        let (files, source) = fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["tracked.txt"]);
    }

    #[test]
    fn answers_stored_under_a_dead_watcher_are_not_reused() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        assert!(fixture.ask_until(Source::Reused).is_empty());
        fixture.stop_watcher();
        // Nothing reports changes now, so the stored answer cannot be trusted.
        std::fs::write(fixture.checkout.root().join("unseen.txt"), "x\n").unwrap();
        let (files, source) = fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["unseen.txt"]);
        // A new watcher starts a new epoch: the answer stored before it is
        // not reused either, until Git has been asked under the new watcher.
        fixture.start_watcher();
        assert_eq!(fixture.ask_until(Source::Reused), ["unseen.txt"]);
    }

    #[test]
    fn a_symbolic_baseline_is_never_stored() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        assert!(fixture.ask_until(Source::Reused).is_empty());
        for _ in 0..3 {
            let (_, source) =
                changed_files_in(&fixture.directory, &fixture.checkout, "HEAD").unwrap();
            assert_eq!(source, Source::Git);
        }
    }

    fn load(counter: &std::sync::atomic::AtomicU64) -> u64 {
        counter.load(Ordering::Relaxed)
    }

    #[test]
    fn an_event_storm_writes_a_bounded_number_of_counters_and_still_asks_git() {
        let mut fixture = Fixture::new();
        fixture.start_watcher();
        assert!(fixture.ask_until(Source::Reused).is_empty());
        let stats = Arc::clone(&fixture.stats);
        let published = || load(&stats.published_initial) + load(&stats.published_claimed);
        let (published_before, rounds_before) = (published(), load(&stats.rounds));
        let started = Instant::now();

        // A build rewriting many files as fast as it can, with nobody asking.
        let root = fixture.checkout.root().to_path_buf();
        let mut writes = 0_u64;
        while writes < 2_000 {
            std::fs::write(
                root.join(format!("storm-{}.txt", writes % 200)),
                writes.to_string(),
            )
            .unwrap();
            writes += 1;
        }
        let elapsed = started.elapsed();
        let (published_during, rounds_during) = (
            published() - published_before,
            load(&stats.rounds) - rounds_before,
        );
        // One counter for the first change after the stored answer's claim;
        // nobody claimed the new counter, so the rest of the storm is free.
        assert!(
            published_during <= 3,
            "{published_during} counters written for {writes} file writes"
        );
        // Every round lasts at least COALESCE while events keep coming.
        let ceiling = (elapsed.as_millis() / COALESCE.as_millis()) as u64 + 3;
        assert!(
            rounds_during <= ceiling,
            "{rounds_during} rounds in {elapsed:?}, ceiling {ceiling}"
        );

        // The answer stored before the storm stops being reused once the
        // storm's events are delivered (a slow runner can deliver the first
        // one late, inside the documented staleness window).
        let files = fixture.ask_until(Source::Git);
        assert_eq!(files.len(), 200, "{files:?}");
        assert!(files.iter().all(|file| file.starts_with("storm-")));
    }

    /// A watcher core driven by hand, with no file-system watcher and no
    /// thread, so every ordering of change, claim, answer and flush is exact.
    struct Driven {
        fixture: Fixture,
        /// Held for its locks.
        _started: Option<imp::Started>,
        core: imp::Core,
        key: String,
        root: PathBuf,
    }

    impl Driven {
        fn new() -> Self {
            let fixture = Fixture::new();
            let root = std::fs::canonicalize(fixture.checkout.root()).unwrap();
            let key = imp::key_for(&root);
            let (started, core) = Self::begin(&fixture.directory, &key, &root);
            Self {
                fixture,
                _started: Some(started),
                core,
                key,
                root,
            }
        }

        /// Start a watcher epoch, watch the worktree and publish its first counter.
        fn begin(directory: &Path, key: &str, root: &Path) -> (imp::Started, imp::Core) {
            let started = imp::start(directory, &AtomicBool::new(false))
                .unwrap()
                .expect("no other watcher holds the lock");
            let mut core = imp::Core::new(started.epoch.clone(), Arc::new(imp::Stats::default()));
            core.watch(
                key.to_string(),
                root.to_path_buf(),
                imp::Placement::Shared { fell_back: false },
            );
            core.flush(directory);
            (started, core)
        }

        fn restart(&mut self) {
            self._started = None;
            let (started, core) = Self::begin(&self.fixture.directory, &self.key, &self.root);
            self._started = Some(started);
            self.core = core;
        }

        /// A file changes and the file system reports it.
        fn change(&mut self, name: &str) {
            let path = self.root.join(name);
            std::fs::write(&path, "x\n").unwrap();
            let event =
                notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any))
                    .add_path(path);
            self.core.record(None, Ok(event));
        }

        fn flush(&mut self) {
            self.core.flush(&self.fixture.directory);
        }

        fn seen_path(&self) -> PathBuf {
            self.fixture.directory.join(SEEN).join(&self.key)
        }

        fn seen(&self) -> String {
            std::fs::read_to_string(self.seen_path()).unwrap()
        }

        /// The identity of `seen/<key>`: every write renames a new file over it.
        fn seen_identity(&self) -> (u64, std::time::SystemTime) {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::metadata(self.seen_path()).unwrap();
            (metadata.ino(), metadata.modified().unwrap())
        }

        fn observe(&self) -> imp::Observed {
            imp::observe(&self.fixture.directory, &self.root, &self.fixture.base)
                .expect("a live watcher with a published counter")
        }

        fn claim(&self, observed: &imp::Observed) {
            assert!(imp::claim(&self.fixture.directory, observed));
        }

        fn git(&self) -> Vec<String> {
            self.fixture
                .checkout
                .changed_files(&self.fixture.base)
                .unwrap()
        }

        fn answer(&self, observed: &imp::Observed, files: &[String]) {
            imp::write_answer(&self.fixture.directory, observed, files);
        }
    }

    #[test]
    fn a_change_after_a_claim_is_never_answered_from_the_old_answer() {
        // Race (a), the dangerous order, and race (c): two commands observe
        // the same counter and ask Git before a change; both store their
        // answers only after the watcher acted on the change.
        let mut driven = Driven::new();
        let first = driven.observe();
        driven.claim(&first);
        let first_files = driven.git();
        let claim_path = imp::claim_path(&driven.fixture.directory, &first);
        let claim_identity = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&claim_path).unwrap().ino()
        };
        let second = driven.observe();
        driven.claim(&second);
        {
            use std::os::unix::fs::MetadataExt;
            let shared = std::fs::metadata(&claim_path).unwrap().ino();
            assert_eq!(
                shared, claim_identity,
                "a second claim of one counter rewrote it"
            );
        }
        let second_files = driven.git();
        let before = driven.seen();
        driven.change("new.txt");
        driven.flush();
        assert_ne!(
            driven.seen(),
            before,
            "a claimed counter must move on a change"
        );
        driven.answer(&first, &first_files);
        driven.answer(&second, &second_files);
        let (files, source) = driven.fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["new.txt"]);
    }

    #[test]
    fn an_answer_stored_before_the_flush_is_outdated_by_it() {
        // Race (b): the answer lands after the event arrived but before the
        // watcher acted on it.
        let mut driven = Driven::new();
        let observed = driven.observe();
        driven.claim(&observed);
        let files = driven.git();
        driven.change("new.txt");
        driven.answer(&observed, &files);
        driven.flush();
        let (files, source) = driven.fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["new.txt"]);
    }

    #[test]
    fn a_claim_landing_before_the_flush_moves_the_counter() {
        // Race (b), claim side: the claim lands between the event and the
        // watcher's check, so the check must see it.
        let mut driven = Driven::new();
        let observed = driven.observe();
        driven.change("new.txt");
        driven.claim(&observed);
        let before = driven.seen();
        driven.flush();
        assert_ne!(driven.seen(), before);
        driven.answer(&observed, &driven.git());
        assert_eq!(driven.fixture.ask().1, Source::Git);
    }

    #[test]
    fn a_claim_after_a_skipped_change_stores_an_answer_that_includes_it() {
        // Race (a), the order the skip relies on: the command observed the
        // counter before the change but claims it only after the watcher
        // decided to skip, so Git runs after the change and sees it.
        let mut driven = Driven::new();
        let observed = driven.observe();
        let identity = driven.seen_identity();
        driven.change("new.txt");
        driven.flush();
        assert_eq!(
            driven.seen_identity(),
            identity,
            "an unclaimed counter was rewritten"
        );
        driven.claim(&observed);
        let files = driven.git();
        assert_eq!(files, ["new.txt"]);
        driven.answer(&observed, &files);
        assert_eq!(
            driven.fixture.ask(),
            (vec!["new.txt".to_string()], Source::Reused)
        );
    }

    #[test]
    fn a_late_claim_of_an_older_counter_does_not_hide_a_newer_claim() {
        let mut driven = Driven::new();
        // A slow command observes the first counter...
        let slow = driven.observe();
        let early = driven.observe();
        driven.claim(&early);
        driven.change("first.txt");
        driven.flush();
        // ...a fast command claims the second counter and asks Git...
        let fast = driven.observe();
        assert_ne!(fast.token(), slow.token());
        driven.claim(&fast);
        let fast_files = driven.git();
        // ...and only then does the slow command claim its older counter.
        driven.claim(&slow);
        driven.change("second.txt");
        driven.flush();
        driven.answer(&fast, &fast_files);
        let (files, source) = driven.fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["first.txt", "second.txt"]);
        // The sweep removes the orphaned claim and keeps the current one.
        let current = driven.observe();
        driven.claim(&current);
        driven.core.sweep_claims(&driven.fixture.directory);
        assert!(!imp::claim_path(&driven.fixture.directory, &slow).exists());
        assert!(imp::claim_path(&driven.fixture.directory, &current).exists());
    }

    #[test]
    fn a_restarted_watcher_ignores_the_previous_epochs_claims_and_answers() {
        // Race (d).
        let mut driven = Driven::new();
        let observed = driven.observe();
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        assert_eq!(driven.fixture.ask().1, Source::Reused);
        driven.restart();
        driven.change("new.txt");
        driven.flush();
        let (files, source) = driven.fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["new.txt"]);
    }

    #[test]
    fn an_unchanged_or_unclaimed_counter_is_never_rewritten() {
        let mut driven = Driven::new();
        let identity = driven.seen_identity();
        for _ in 0..3 {
            driven.flush();
        }
        assert_eq!(
            driven.seen_identity(),
            identity,
            "an unchanged counter was rewritten"
        );
        for name in ["one.txt", "two.txt", "three.txt"] {
            driven.change(name);
            driven.flush();
        }
        assert_eq!(
            driven.seen_identity(),
            identity,
            "an unclaimed counter was rewritten"
        );
        let stats = &driven.core.stats;
        assert_eq!(load(&stats.published_initial), 1);
        assert_eq!(load(&stats.published_claimed), 0);
        assert_eq!(load(&stats.skipped_unclaimed), 3);
    }

    /// A second worktree watched by `driven`'s watcher, with its own
    /// repository and baseline.
    struct Other {
        fixture: Fixture,
        key: String,
        root: PathBuf,
    }

    impl Other {
        fn watched_by(driven: &mut Driven) -> Self {
            Self::placed(driven, imp::Placement::Shared { fell_back: false })
        }

        fn placed(driven: &mut Driven, placement: imp::Placement) -> Self {
            let fixture = Fixture::new();
            let root = std::fs::canonicalize(fixture.checkout.root()).unwrap();
            let key = imp::key_for(&root);
            driven.core.watch(key.clone(), root.clone(), placement);
            driven.flush();
            Self { fixture, key, root }
        }

        fn seen(&self, driven: &Driven) -> String {
            std::fs::read_to_string(driven.fixture.directory.join(SEEN).join(&self.key)).unwrap()
        }

        /// Observe, claim, ask Git and store the answer, as a command does.
        fn answer(&self, driven: &Driven) {
            let observed = imp::observe(&driven.fixture.directory, &self.root, &self.fixture.base)
                .expect("a live watcher with a published counter");
            assert!(imp::claim(&driven.fixture.directory, &observed));
            let files = self
                .fixture
                .checkout
                .changed_files(&self.fixture.base)
                .unwrap();
            imp::write_answer(&driven.fixture.directory, &observed, &files);
        }

        fn ask(&self, driven: &Driven) -> Source {
            changed_files_in(
                &driven.fixture.directory,
                &self.fixture.checkout,
                &self.fixture.base,
            )
            .unwrap()
            .1
        }
    }

    fn rescan() -> notify::Result<notify::Event> {
        Ok(notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan))
    }

    #[test]
    fn a_loss_on_one_worktrees_own_stream_outdates_only_that_worktree() {
        let mut driven = Driven::new();
        let other = Other::watched_by(&mut driven);
        let observed = driven.observe();
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        other.answer(&driven);
        let (mine_before, other_before) = (driven.seen(), other.seen(&driven));

        // A flagged loss and an error, both from this worktree's own stream.
        let key = driven.key.clone();
        driven.core.record(Some(key.as_str()), rescan());
        driven
            .core
            .record(Some(key.as_str()), Err(notify::Error::generic("lost")));
        driven.flush();

        assert_ne!(
            driven.seen(),
            mine_before,
            "the losing stream's counter must move"
        );
        assert_eq!(driven.fixture.ask().1, Source::Git);
        assert_eq!(
            other.seen(&driven),
            other_before,
            "another stream's counter moved"
        );
        assert_eq!(other.ask(&driven), Source::Reused);
        assert_eq!(load(&driven.core.stats.rescans_scoped), 2);
        assert_eq!(load(&driven.core.stats.rescans), 0);
    }

    #[test]
    fn a_change_on_one_worktrees_own_stream_outdates_only_that_worktree() {
        let mut driven = Driven::new();
        let other = Other::watched_by(&mut driven);
        let observed = driven.observe();
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        other.answer(&driven);
        let other_before = other.seen(&driven);

        // The event names a path in neither worktree: a worktree's own
        // stream is trusted to report only its worktree, whatever form the
        // path takes.
        let key = driven.key.clone();
        std::fs::write(driven.root.join("new.txt"), "x\n").unwrap();
        let event = notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any))
            .add_path(PathBuf::from("/elsewhere/new.txt"));
        driven.core.record(Some(key.as_str()), Ok(event));
        driven.flush();

        let (files, source) = driven.fixture.ask();
        assert_eq!(source, Source::Git);
        assert_eq!(files, ["new.txt"]);
        assert_eq!(other.seen(&driven), other_before);
        assert_eq!(other.ask(&driven), Source::Reused);
    }

    #[test]
    fn a_loss_on_the_shared_stream_outdates_every_worktree() {
        let mut driven = Driven::new();
        let other = Other::watched_by(&mut driven);
        let observed = driven.observe();
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        other.answer(&driven);

        driven.core.record(None, rescan());
        driven.flush();

        assert_eq!(driven.fixture.ask().1, Source::Git);
        assert_eq!(other.ask(&driven), Source::Git);
        assert_eq!(load(&driven.core.stats.rescans), 1);
    }

    #[test]
    fn each_reason_to_ask_git_is_told_apart() {
        let mut driven = Driven::new();
        let directory = driven.fixture.directory.clone();
        let observed = driven.observe();
        assert_eq!(
            imp::read_answer(&directory, &observed).unwrap_err(),
            Miss::NoAnswer
        );
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        // Nothing changed: the stored answer is reused.
        assert_eq!(
            imp::read_answer(&directory, &driven.observe()),
            Ok(Vec::new())
        );

        // Another baseline.
        let other_base = "0".repeat(40);
        let elsewhere = imp::observe(&directory, &driven.root, &other_base).unwrap();
        assert_eq!(
            imp::read_answer(&directory, &elsewhere).unwrap_err(),
            Miss::BaseChanged
        );

        // A symbolic baseline is never observed.
        assert_eq!(
            imp::observe(&directory, &driven.root, "HEAD").err(),
            Some(Miss::SymbolicBase)
        );

        // A new commit rewrites the index, before any file event arrives.
        std::fs::write(driven.root.join("tracked.txt"), "two\n").unwrap();
        git(&driven.root, &["commit", "-q", "-am", "second"]);
        assert_eq!(
            imp::read_answer(&directory, &driven.observe()).unwrap_err(),
            Miss::IndexChanged
        );

        // A reported change after the claim moves the counter.
        driven.change("new.txt");
        driven.flush();
        assert_eq!(
            imp::read_answer(&directory, &driven.observe()).unwrap_err(),
            Miss::CounterMoved
        );

        // An unreadable index is never guessed at.
        std::fs::remove_file(driven.root.join(".git").join("index")).unwrap();
        assert_eq!(
            imp::observe(&directory, &driven.root, &driven.fixture.base).err(),
            Some(Miss::IndexUnreadable)
        );
        assert_eq!(driven.fixture.ask().1, Source::Git);

        // No watcher, no reuse.
        driven._started = None;
        assert_eq!(
            imp::observe(&directory, &driven.root, &driven.fixture.base).err(),
            Some(Miss::NoWatcher)
        );
    }

    #[test]
    fn watching_another_worktree_on_its_own_stream_keeps_this_answer() {
        let mut fixture = Fixture::new();
        fixture.start_watcher_with(2);
        assert!(fixture.ask_until(Source::Reused).is_empty());
        // A second worktree is asked about: the watcher starts its stream.
        let other = Fixture::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, source) =
                changed_files_in(&fixture.directory, &other.checkout, &other.base).unwrap();
            if source == Source::Reused {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the second worktree was never answered from its stored answer"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // With a shared stream that watch-set change would have outdated the
        // first worktree's claimed counter.
        assert_eq!(fixture.ask().1, Source::Reused);
        assert_eq!(load(&fixture.stats.rescans), 0);
        assert!(load(&fixture.stats.watch_set_changes) >= 2);
    }

    #[test]
    fn a_shared_stream_still_outdates_every_answer_when_the_watch_set_changes() {
        let mut fixture = Fixture::new();
        fixture.start_watcher_with(0);
        assert!(fixture.ask_until(Source::Reused).is_empty());
        let rescans = load(&fixture.stats.rescans);
        let other = Fixture::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while load(&fixture.stats.rescans) == rescans {
            let _ = changed_files_in(&fixture.directory, &other.checkout, &other.base).unwrap();
            assert!(
                Instant::now() < deadline,
                "the second worktree was never watched"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // The flush after the review moves the claimed counter.
        fixture.ask_until(Source::Git);
    }

    #[test]
    fn a_loss_on_the_shared_stream_leaves_own_stream_answers_reusable() {
        let mut driven = Driven::new();
        let own = Other::placed(&mut driven, imp::Placement::Own);
        let observed = driven.observe();
        driven.claim(&observed);
        driven.answer(&observed, &driven.git());
        own.answer(&driven);
        let own_before = own.seen(&driven);

        driven.core.record(None, rescan());
        driven
            .core
            .record(None, Err(notify::Error::generic("lost")));
        driven.flush();

        // The driven worktree is on the shared stream; the other has its own.
        assert_eq!(driven.fixture.ask().1, Source::Git);
        assert_eq!(
            own.seen(&driven),
            own_before,
            "an own stream's counter moved"
        );
        assert_eq!(own.ask(&driven), Source::Reused);
    }

    #[test]
    fn worktrees_past_the_own_stream_cap_go_on_the_shared_stream() {
        let holder = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = (0..3)
            .map(|index| {
                let path = holder.path().join(format!("worktree-{index}"));
                std::fs::create_dir_all(&path).unwrap();
                path
            })
            .collect();
        let (sender, _events) = std::sync::mpsc::channel();
        let mut streams = imp::Streams::new(sender, 1);
        assert_eq!(streams.watch("a", &paths[0]), Some(imp::Placement::Own));
        assert_eq!(
            streams.watch("b", &paths[1]),
            Some(imp::Placement::Shared { fell_back: true })
        );
        assert_eq!(
            streams.watch("c", &paths[2]),
            Some(imp::Placement::Shared { fell_back: true })
        );
        assert_eq!(
            (
                streams.own_streams(),
                streams.shared_streams(),
                streams.on_shared()
            ),
            (1, 1, 2)
        );
        // A freed own stream is not handed to a worktree already placed.
        streams.unwatch("a", &paths[0], imp::Placement::Own);
        streams.unwatch("b", &paths[1], imp::Placement::Shared { fell_back: true });
        assert_eq!((streams.own_streams(), streams.on_shared()), (0, 1));
        streams.unwatch("c", &paths[2], imp::Placement::Shared { fell_back: true });
        assert_eq!((streams.on_shared(), streams.shared_streams()), (0, 0));
        // A worktree whose watch cannot start anywhere is not placed.
        assert_eq!(streams.watch("d", &holder.path().join("missing")), None);

        // With no own streams allowed, nothing counts as a fallback.
        let (sender, _events) = std::sync::mpsc::channel();
        let mut shared_only = imp::Streams::new(sender, 0);
        assert_eq!(
            shared_only.watch("a", &paths[0]),
            Some(imp::Placement::Shared { fell_back: false })
        );
        assert_eq!(shared_only.own_streams(), 0);
    }

    #[test]
    fn the_watcher_counts_worktrees_that_fell_back_to_the_shared_stream() {
        let mut fixture = Fixture::new();
        fixture.start_watcher_with(1);
        assert!(fixture.ask_until(Source::Reused).is_empty());
        let other = Fixture::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while load(&fixture.stats.watched_on_shared) == 0 {
            let _ = changed_files_in(&fixture.directory, &other.checkout, &other.base).unwrap();
            assert!(
                Instant::now() < deadline,
                "the second worktree was never watched"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let stats = &fixture.stats;
        assert_eq!(load(&stats.watch_fell_back_to_shared), 1);
        assert_eq!(load(&stats.own_streams), 1);
        assert_eq!(load(&stats.shared_streams), 1);
        assert_eq!(load(&stats.watched_on_shared), 1);
        assert_eq!(load(&stats.own_stream_cap), 1);
        // Starting the shared stream for the second worktree left the first
        // worktree's own stream, and its claimed counter, alone.
        assert_eq!(fixture.ask().1, Source::Reused);
    }

    #[test]
    fn an_unwatchable_worktree_is_retried_with_a_doubling_delay() {
        let mut retries = imp::Retries::default();
        let start = Instant::now();
        assert!(retries.due("k", start));
        let mut delays = Vec::new();
        let mut now = start;
        for _ in 0..12 {
            retries.failed("k", now);
            let delay = retries.delay("k").unwrap();
            delays.push(delay.as_secs());
            assert!(!retries.due("k", now + delay - Duration::from_millis(1)));
            now += delay;
            assert!(retries.due("k", now));
        }
        assert_eq!(&delays[..9], &[1, 2, 4, 8, 16, 32, 64, 128, 240]);
        assert!(delays[9..].iter().all(|delay| *delay == 240));
        // Another worktree is unaffected, and success starts over.
        assert!(retries.due("other", start));
        retries.forget("k");
        assert!(retries.due("k", start));
        retries.failed("k", start);
        assert_eq!(retries.delay("k"), Some(Duration::from_secs(1)));
    }

    #[test]
    fn review_backs_off_a_worktree_that_cannot_be_watched_and_resets_on_success() {
        let fixture = Fixture::new();
        let directory = &fixture.directory;
        let started = imp::start(directory, &AtomicBool::new(false))
            .unwrap()
            .expect("no other watcher holds the lock");
        let (sender, _events) = std::sync::mpsc::channel();
        let mut streams = imp::Streams::new(sender, 1);
        let mut retries = imp::Retries::default();
        let mut core = imp::Core::new(started.epoch.clone(), Arc::new(imp::Stats::default()));
        let root = std::fs::canonicalize(fixture.checkout.root()).unwrap();
        let key = imp::key_for(&root);
        // Asking about the worktree makes the next review try to watch it.
        assert!(imp::observe(directory, &root, &fixture.base).is_err());

        // On Linux a directory nobody may read cannot be watched (unless the
        // tests run as root, where the failure part has nothing to show).
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let set = |mode| {
                std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap()
            };
            set(0o000);
            imp::review(directory, &mut streams, &mut retries, &mut core);
            let failed = load(&core.stats.watch_failures) == 1;
            if failed {
                assert_eq!(retries.delay(&key), Some(Duration::from_secs(1)));
                // The very next review does not build another watcher.
                imp::review(directory, &mut streams, &mut retries, &mut core);
                assert_eq!(load(&core.stats.watch_failures), 1);
                assert_eq!(load(&core.stats.watch_retries_deferred), 1);
            }
            set(0o755);
            if !failed {
                return;
            }
        }
        #[cfg(not(target_os = "linux"))]
        retries.failed(&key, Instant::now());

        // Not yet due: skipped.
        let deferred = load(&core.stats.watch_retries_deferred);
        imp::review(directory, &mut streams, &mut retries, &mut core);
        assert_eq!(load(&core.stats.watch_retries_deferred), deferred + 1);
        assert_eq!(streams.own_streams(), 0);
        // Due again (one second later), it is watched and its retry state
        // is forgotten.
        std::thread::sleep(Duration::from_millis(1100));
        imp::review(directory, &mut streams, &mut retries, &mut core);
        assert_eq!(streams.own_streams(), 1);
        assert_eq!(retries.delay(&key), None);
        drop(started);
    }

    #[test]
    fn stale_temporaries_are_removed_at_startup() {
        let fixture = Fixture::new();
        let directory = &fixture.directory;
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        let mut stale = Vec::new();
        for folder in [WANTED, ANSWERS, SEEN] {
            std::fs::create_dir_all(directory.join(folder)).unwrap();
            stale.push(directory.join(folder).join(".0123456789ab.4242.7"));
        }
        stale.push(directory.join(".epoch.4242.3"));
        for path in &stale {
            std::fs::write(path, "x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        // A command may be mid-write right now: a fresh temporary stays.
        let fresh = directory.join(ANSWERS).join(".0123456789ab.4243.0");
        std::fs::write(&fresh, "x").unwrap();
        let started = imp::start(directory, &AtomicBool::new(false))
            .unwrap()
            .expect("no other watcher holds the lock");
        for path in &stale {
            assert!(!path.exists(), "{} was left behind", path.display());
        }
        assert!(fresh.exists(), "a temporary being written was removed");
        drop(started);
    }
}

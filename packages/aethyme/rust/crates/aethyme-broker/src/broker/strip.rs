//! Strip catalogued regenerable directories out of closed checkouts, without
//! walking them, before anything judges what is left.
//!
//! Deciding whether a closed checkout may be deleted used to walk its whole
//! dependency tree through Git, several times, under a deadline: on a busy
//! repository one run judged four checkouts in 15 minutes and retired none,
//! while ten were created per hour. A prepared checkout is mostly
//! `node_modules` (1.6 of 2.4 GiB, ~127,000 files), which is regenerable by
//! definition. So it goes first, in O(1) per directory:
//!
//! 1. find the catalogued directories ([`StripKind`]: `node_modules`,
//!    `.pnpm-store`, `.venv`, Cargo `target`) by looking only where they
//!    live: the checkout's own top level, its sub-directories (a `backend/`
//!    or `packages/` holding a sub-project) and theirs, by directory listing
//!    and `lstat`, never entering a catalogued directory, `.git` or
//!    `.aethyme`. No Git walk: Git's ignored-file listing reads the whole
//!    source tree and took ~16 s per checkout on the busiest repository,
//!    so a pass finished almost nothing;
//! 2. prove them cheaply and without recursion, all of a checkout's
//!    candidates in two Git calls: `git check-ignore` on the directories
//!    themselves (ignored), `git ls-files -- <dirs>` naming no file under
//!    any (no tracked file: an index read, bounded output), every path
//!    component a real directory on the checkout's device (no symlink, no
//!    mount point), the producing tool's witness present and no nested
//!    repository at its top, and the checkout used by no process (the run's
//!    single open-file observation);
//! 3. rename it into the pool's existing trash with one exclusive
//!    same-volume rename, recorded first like a retired checkout; the paced
//!    host deleter unlinks it later. No archive: the content is regenerable.
//!
//! Safety invariants, each a refusal that keeps the directory where it is:
//!
//! - never a checkout of an open session, or one overlapping an open
//!   session's checkout, or one whose recorded holder is alive or unknown,
//!   or one a process has as its working directory or holds a file open in,
//!   or one with a lease, a running gate or an unresolved operation;
//! - never a directory that is tracked (or holds a tracked file), not
//!   ignored, a symlink (itself or any component above it), on another
//!   device, outside the catalogue, or missing its witness;
//! - never a path that may have been reused since it was judged: asked
//!   again under the lifecycle claim ([`Broker::reused_path_keep`]: another
//!   open session at the path, a row that judges the folder instead
//!   ([`path_superseded_by`]), a live holder, a folder born after the last
//!   close recorded there, a start holding the folder's reservation);
//!
//! The pass starts from folders that exist (one listing of each pool
//! directory, mapped to the sessions recorded there), judges each folder
//! once through the row that owns it, and counts the backlog only after it
//! stripped, so counting never spends the stripping budget.
//! - any check that fails or cannot complete keeps the directory;
//! - only same-volume renames; never a copy followed by a delete.
//!
//! Everything not in the catalogue is untouched and goes through the
//! existing careful retirement path, which then judges a small tree.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

mod backlog_checks;
mod backlog_observation;
mod checkout_strip_removal;
mod closed_strip_removal;
mod discovery;
mod git_probe;
mod holder_checks;
mod kinds;
mod path_reuse_checks;
mod pnpm_checks;
mod pool_checks;
mod proof_checks;
mod proven_move_removal;
mod refusal_counters;
mod strip_entry_removal;
mod timing;
mod witness_checks;

use backlog_checks::backlog_tombstone;
#[cfg(test)]
use backlog_checks::is_backlog_tombstone;
use backlog_checks::list_directory_names;
#[cfg(test)]
pub(crate) use backlog_checks::set_before_backlog_hook;
pub(crate) use discovery::note_discovery_outcome;
pub(crate) use discovery::regenerable_candidates;
use git_probe::git_probe;
#[cfg(test)]
pub(crate) use git_probe::set_probes_fail_for_tests;
pub(crate) use path_reuse_checks::checkout_created_ms;
use path_reuse_checks::judges_before;
pub(crate) use path_reuse_checks::path_superseded_by;
pub(crate) use path_reuse_checks::superseder_of;
pub(crate) use pnpm_checks::pnpm_member_node_modules;
#[cfg(test)]
use pnpm_checks::read_shim_bounded;
use pool_checks::judge_key;
#[cfg(test)]
use proof_checks::prove_on_disk;
#[cfg(test)]
#[cfg(test)]
pub(crate) use proof_checks::prove_strippable;
pub(crate) use proof_checks::prove_strippable_all;
use refusal_counters::note_move_failure;
use refusal_counters::note_refusal;
use refusal_counters::refused_counter;
pub(super) use refusal_counters::transient_refusals;
pub(super) use timing::elapsed_ms;
pub(crate) use timing::strip_backoff_delay_ms;
pub(crate) use witness_checks::venv_unexpected_names;

/// Checkouts the strip pass looks at per run, at most. Each costs a few
/// cheap Git reads and O(1) renames, so this is a cap, not a budget.
pub(crate) const STRIP_CHECKOUTS_PER_RUN: usize = 200;

/// The longest a background strip's proofs run under the lifecycle claim,
/// which a foreground `start` or `finish` waits for.
const STRIP_PROOF_UNDER_CLAIM_BUDGET: Duration = Duration::from_secs(5);

/// Meta key: sessions whose checkout the strip pass already handled, with
/// the close time it saw (JSON: session id to `closed_at`), so the next run
/// does not list the same checkout again. A session closed again later (it
/// was reused) is looked at again.
pub(crate) const CHECKOUT_STRIP_DONE_KEY: &str = "checkout_strip.done";

/// Meta key: the effective `venv_markers` (JSON: sorted names) the memo in
/// [`CHECKOUT_STRIP_DONE_KEY`] was written under. A marker the set gained
/// since sets the memo aside, so a checkout kept as `unexpected_content`
/// under the old declarations is judged again; a lost one (a failed tip
/// read) does not, and the set is never recorded after a failed tip read.
pub(crate) const CHECKOUT_STRIP_MARKERS_KEY: &str = "checkout_strip.done_venv_markers";

/// Meta key: sessions whose checkout folder was proven absent (ENOENT, its
/// pool directory listable), with the close time seen (JSON: session id to
/// `closed_at`); dropped when the folder shows up again in its pool's
/// listing.
pub(crate) const CHECKOUT_STRIP_ABSENT_KEY: &str = "checkout_strip.absent";

/// Meta key: checkout folders the backlog census last found to be retired
/// checkouts' tombstones, with the folder's identity then (JSON: path to
/// `[device, inode, modification time in ns]`). A folder whose identity is
/// unchanged is still that tombstone: replacing or removing the note, or
/// adding anything beside it, changes the folder's modification time, and
/// a folder put in its place is another inode.
pub(crate) const CHECKOUT_BACKLOG_TOMBSTONES_KEY: &str = "checkout_strip.backlog_tombstones";

/// Remembered handled sessions at most; the lowest ids go first.
const STRIP_DONE_MAX: usize = 16_384;

/// Meta key: checkouts whose directories were last kept only for a
/// transient reason (`probe_failed`, `deadline`, `move_failed`), with when
/// they may be looked at again (JSON: session id to [`StripBackoff`]).
pub(crate) const CHECKOUT_STRIP_BACKOFF_KEY: &str = "checkout_strip.backoff";

/// The first retry delay after a transient keep; it doubles per failure.
const STRIP_BACKOFF_BASE_MS: i64 = 5 * 60_000;

/// The longest retry delay.
const STRIP_BACKOFF_MAX_MS: i64 = 4 * 3_600_000;

/// Backed-off checkouts remembered at most; the earliest due go first.
const STRIP_BACKOFF_ENTRIES_MAX: usize = 4_096;

/// Names kept as a virtual environment's unexpected content, remembered for
/// `broker status` at most, and for how long after they were last seen.
const VENV_UNEXPECTED_NAMES_MAX: usize = 16;

const VENV_UNEXPECTED_KEPT_MS: i64 = 7 * 86_400_000;

/// Characters of one reported name, at most.
const REPORTED_NAME_MAX: usize = 128;

/// Closed or cleaned sessions read per strip pass, at most.
const STRIP_CANDIDATES_MAX: usize = 100_000;

/// Bytes at most read from one probe's output.
const STRIP_PROBE_OUTPUT_MAX: usize = 64 * 1024;

/// The longest one probe may take, under the caller's deadline.
const STRIP_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Days of daily counters kept.
pub(super) const STRIP_DAYS_KEPT: usize = 14;

/// `broker status` advises once this many closed-session checkout folders
/// are still on disk.
pub(crate) const CLOSED_CHECKOUT_BACKLOG_ADVICE_AT: usize = 50;

pub(super) const DAY_MS: i64 = 86_400_000;

/// Directory levels below the checkout whose catalogued children discovery
/// looks for: the top level (`node_modules`), a sub-project
/// (`backend/.venv`) and a workspace member (`apps/web/node_modules`). The
/// deepest level is probed by `lstat` of the catalogued names, not listed.
const DISCOVERY_DEPTH: usize = 2;

/// Directories discovery looks into per checkout, at most.
const DISCOVERY_DIRECTORIES_MAX: usize = 1_024;

/// Entries discovery reads from one directory listing, at most.
const DISCOVERY_ENTRIES_MAX: usize = 4_096;

/// Candidates proved per checkout, at most (two Git calls take them all).
const DISCOVERY_CANDIDATES_MAX: usize = 256;

/// Entries read from one pool directory listing before falling back to one
/// `lstat` per recorded folder.
const POOL_LISTING_MAX: usize = 200_000;

/// The longest the backlog count may take after the strip.
const BACKLOG_BUDGET: Duration = Duration::from_secs(5);

/// The longest the pool listings may take; past it each folder is checked
/// on its own, just before it is judged.
const POOL_LISTING_BUDGET: Duration = Duration::from_secs(10);

/// The longest one checkout may take, so a slow one never consumes the
/// pass (it is kept as `deadline` and backed off).
const STRIP_CHECKOUT_BUDGET: Duration = Duration::from_secs(15);

/// Checkouts a pass judges before it spends time on pool-wide accounting
/// (the `closed_with_regenerable` count), unless it ran out of candidates.
const STRIP_MIN_JUDGED_BEFORE_ACCOUNTING: usize = 10;

/// Meta key: where the last pass stopped (the judge's close time and
/// session id), so the next pass goes on from there, oldest close first,
/// wrapping at the end, instead of starting from the front again.
pub(crate) const CHECKOUT_STRIP_CURSOR_KEY: &str = "checkout_strip.cursor";

/// Directories the deepest discovery level probes per checkout, at most:
/// each probe costs `lstat`s, slow on a drive under deletion.
const DISCOVERY_DEEPEST_DIRECTORIES_MAX: usize = 32;

/// One checkout's retry backoff after transient keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct StripBackoff {
    /// The session's close time when it was kept: a checkout closed again
    /// (it changed) starts afresh.
    pub closed_at: i64,
    /// Consecutive passes that kept it for a transient reason.
    pub failures: u32,
    /// Not looked at again before this (epoch ms).
    pub until_ms: i64,
}

/// What one strip pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckoutStripReport {
    /// Closed-session checkout folders found on disk, one judge each.
    pub folders_found: usize,
    /// Judged paths whose folder is gone (by the pool listing).
    pub folders_missing: usize,
    /// Of those, skipped because an earlier pass handled the same close.
    pub skipped_remembered: usize,
    /// Of those, skipped because a transient keep's backoff has not passed
    /// (never counted toward the per-run cap).
    pub skipped_backoff: usize,
    /// Checkouts this pass kept only for a transient reason, now backed off.
    pub backoff_set: usize,
    /// Names that kept a virtual environment as `unexpected_content`
    /// (bounded; names only, never content).
    pub venv_unexpected: BTreeSet<String>,
    pub checkouts_examined: usize,
    /// Of those, checkouts that passed every precondition and were listed
    /// through Git; the per-run cap counts these, so checkouts refused
    /// before any Git work never starve newer ones.
    pub checkouts_listed: usize,
    pub checkouts_stripped: usize,
    /// Catalogued directories discovery found in the listed checkouts.
    pub candidates_found: usize,
    pub directories_stripped: usize,
    /// Refusals by reason code: a checkout-level code keeps the whole
    /// checkout, a directory-level one only that directory.
    pub refused: BTreeMap<String, usize>,
    /// Of the `move_failed` refusals, by `<step>.<cause>`.
    pub move_failed_causes: BTreeMap<String, usize>,
    /// The cap or the deadline stopped the pass with checkouts left.
    pub more_remaining: bool,
    /// The run's open-file observation could not be taken: nothing was
    /// stripped from the checkout that needed it, and the pass stopped.
    pub process_use_unavailable: bool,
    /// Milliseconds spent finding the folders, then discovering, proving
    /// and renaming.
    pub folder_listing_ms: u64,
    pub discover_ms: u64,
    pub prove_ms: u64,
    pub move_ms: u64,
    /// Checkout folders as the pass found them (counts only, no walk).
    pub backlog: CheckoutBacklog,
}

/// Checkout folders on disk, counted from the broker's records with one
/// `lstat` per folder and per top-level catalogued name: no byte walk.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutBacklog {
    /// Distinct session checkout folders that exist.
    pub folders: usize,
    /// Of those, folders whose sessions are all closed or cleaned and that
    /// no open session uses.
    pub closed_folders: usize,
    /// Of those, folders still holding a top-level catalogued regenerable
    /// directory (nested ones are not counted).
    pub closed_with_regenerable: usize,
    pub observed_at_ms: i64,
    /// The count of `closed_with_regenerable` ran out of its budget and
    /// covers only part of the closed folders.
    #[serde(default)]
    pub regenerable_partial: bool,
}

/// One day's comparable counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutStripDay {
    /// Sessions created that day (UTC): the checkouts that arrived.
    #[serde(default)]
    pub sessions_created: usize,
    /// Sessions whose close was recorded that day (UTC).
    pub sessions_closed: usize,
    /// Checkouts the retirement lane moved into the trash that day.
    pub checkouts_retired: usize,
    /// Of those, leftover folders of sessions already recorded as cleaned.
    #[serde(default)]
    pub cleaned_leftovers_retired: usize,
    pub checkouts_stripped: usize,
    pub directories_stripped: usize,
    /// Idle open sessions stripped that day.
    #[serde(default)]
    pub idle_checkouts_stripped: usize,
    /// Bytes of stripped directories the deleter removed that day.
    pub bytes_freed: u64,
}

/// Strip progress kept across runs, for the storage ledger and `status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutStripProgress {
    pub last_checkouts_examined: usize,
    pub last_checkouts_stripped: usize,
    pub last_directories_stripped: usize,
    #[serde(default)]
    pub last_refused: BTreeMap<String, usize>,
    #[serde(default)]
    pub last_phase_ms: BTreeMap<String, u64>,
    #[serde(default)]
    pub backlog: CheckoutBacklog,
    /// Bytes of stripped directories the deleter removed, all runs.
    #[serde(default)]
    pub bytes_freed_total: u64,
    /// Daily counters by UTC day number (epoch ms / 86,400,000).
    #[serde(default)]
    pub days: BTreeMap<i64, CheckoutStripDay>,
    /// Names that kept a virtual environment as `unexpected_content`, with
    /// when they were last seen (epoch ms), for 7 days; a name the
    /// repository has since declared under `[cleanup] venv_markers` drops.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub venv_unexpected: BTreeMap<String, i64>,
    /// Open sessions idle past `[cleanup] idle_strip_after_hours` whose
    /// current stretch of inactivity the idle strip has not handled yet.
    #[serde(default)]
    pub idle_backlog: usize,
    /// Open sessions the last run's idle strip stripped.
    #[serde(default)]
    pub last_idle_checkouts_stripped: usize,
}

/// A catalogued directory found in a checkout, not yet proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StripCandidate {
    /// Relative to the checkout, slash-separated, no trailing slash.
    pub relative: String,
    pub kind: StripKind,
}

/// The directories the strip may move, each with the witness that must be
/// present for it to count as that tool's output. Deliberately narrower than
/// the unattended artifact catalogue: a strip is unattended and removes the
/// whole directory, so every witness fails closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StripKind {
    /// `node_modules`: a package manager's own marker at its top
    /// (`.modules.yaml`, `.package-lock.json`, `.yarn-integrity`) or pnpm's
    /// `.pnpm` directory.
    NodeModules,
    /// `.pnpm-store`: pnpm's store layout, a `v<digit>...` directory.
    PnpmStore,
    /// `.venv`: `pyvenv.cfg`, and nothing at its top outside the usual
    /// virtual-environment layout.
    Venv,
    /// Cargo `target`: `CACHEDIR.TAG` carrying the standard signature.
    CargoTarget,
}

/// Top-level entries a virtual environment may hold.
const VENV_LAYOUT: &[&str] = &[
    "bin",
    "lib",
    "lib64",
    "include",
    "share",
    "etc",
    "pyvenv.cfg",
    ".gitignore",
    "Scripts",
    "man",
];

/// Top-level entries read at most to judge a witness.
const WITNESS_ENTRY_LIMIT: usize = 4_096;

/// Files Python environment tools themselves write at a virtual
/// environment's top beside the layout (uv's cache tag and lock).
const VENV_TOOL_MARKERS: &[&str] = &["CACHEDIR.TAG", ".lock"];

/// The first bytes of a `CACHEDIR.TAG` under the Cache Directory Tagging
/// specification.
const CACHEDIR_TAG_SIGNATURE: &[u8; 43] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Which lane asked a checkout's regenerable directories to be discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiscoveryLane {
    /// The closed-checkout strip.
    Closed,
    /// The idle-session strip's candidate listing.
    Idle,
    /// The idle strip's re-sample of a checkout it kept.
    IdleKeptSample,
}

#[cfg(test)]
thread_local! {
    /// Makes every strip probe fail, as a Git that cannot complete would.
    static PROBES_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// Makes moving the candidate at this relative path fail.
    pub(crate) static FAIL_MOVE_FOR_TEST: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Bytes a `.bin` shim may hold, at most.
const PNPM_BIN_SHIM_MAX_BYTES: u64 = 64 * 1024;

/// Tool-cache directories a pnpm member's `node_modules` may hold at its top
/// level besides links: regenerable, never source.
const PNPM_MEMBER_TOOL_CACHES: [&str; 3] = [".vite", ".vite-temp", ".cache"];

/// Metric attachment of failed strip moves, keyed `<step>.<cause>`.
const MOVE_FAILURES_ATTACHMENT: &str = "checkout_strip_move_failures";

/// What `broker start`'s pressure pass did.
pub(crate) struct PressureRelief {
    pub report: CheckoutStripReport,
    /// Bytes the deleter freed.
    pub freed: u64,
    pub strip_ms: u64,
    pub drain_ms: u64,
}

/// One checkout's outcome.
enum CheckoutStrip {
    /// Stripped this many directories (zero: nothing catalogued was left).
    Done(usize),
    /// Kept whole, by code.
    Refused(&'static str),
}

/// How long after a session's creation its checkout folder may still be
/// born without reading as recreated (see `reused_path_keep`).
const CREATION_SLACK_MS: i64 = 60_000;

/// The checkout a strip moves directories out of, and the pool whose trash
/// receives them.
#[derive(Clone, Copy)]
pub(super) struct StripTarget<'a> {
    pub session_id: i64,
    pub worktree: &'a Path,
    pub pool: &'a Path,
}

/// What one checkout's strip is judged with besides the run's evidence.
#[derive(Clone, Copy)]
struct StripContext<'a> {
    /// The repository's `[cleanup] venv_markers`.
    venv_markers: &'a [String],
    /// At `finish`, the agent finishing the session: its own holder record
    /// does not keep the checkout.
    finishing_caller: Option<&'a crate::session_holder::AgentProcess>,
}

/// Folder existence from one listing of each pool directory: the busiest
/// repository records ~7,600 sessions for ~850 folders, and on its external
/// drive, while the trash deleter runs, every metadata call takes ~120 ms.
/// The listing's own entry types (no `lstat` per name) say which names are
/// real directories; 0.8.122 confirmed each listed name with an `lstat`,
/// which took 86.7 s for ~720 folders and starved the whole pass. A pool
/// directory that cannot be listed completely before `deadline` answers
/// `None` (unknown), and the caller checks that folder itself.
#[derive(Default)]
pub(super) struct PoolListing {
    parents: BTreeMap<PathBuf, Option<BTreeSet<std::ffi::OsString>>>,
}

#[cfg(test)]
thread_local! {
    /// Runs when the backlog count starts, after the strip.
    static BEFORE_BACKLOG: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A repository with an ignored top-level and nested `node_modules`, an
    /// unignored `vendor` and a tracked file.
    fn checkout() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "node_modules/\ntarget/\n").unwrap();
        std::fs::write(root.join("README.md"), "readme\n").unwrap();
        std::fs::create_dir_all(root.join("packages/app")).unwrap();
        std::fs::write(root.join("packages/app/package.json"), "{}\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "init"]);
        for dir in ["node_modules/left-pad", "packages/app/node_modules/dep"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("index.js"), "x\n").unwrap();
        }
        for dir in ["node_modules", "packages/app/node_modules"] {
            std::fs::write(root.join(dir).join(".package-lock.json"), "{}\n").unwrap();
        }
        dir
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    #[test]
    fn collapsed_listing_finds_top_level_and_nested_node_modules() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        let found = regenerable_candidates(&root, far()).unwrap();
        let mut names = found
            .iter()
            .map(|candidate| candidate.relative.clone())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["node_modules", "packages/app/node_modules"]);
        for candidate in &found {
            assert_eq!(prove_strippable(&root, candidate, far()), Ok(()));
        }
    }

    /// Git's collapsed listing prints an ignored directory once and does not
    /// list its contents, however many files it holds.
    #[test]
    fn collapsed_listing_does_not_list_inside_an_ignored_directory() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        for index in 0..2_000 {
            let sub = root.join(format!("node_modules/pkg{index}"));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join("index.js"), "x\n").unwrap();
        }
        let output = Command::new("git")
            .args([
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ])
            .current_dir(&root)
            .output()
            .unwrap();
        let records = output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .map(|record| String::from_utf8_lossy(record).into_owned())
            .collect::<Vec<_>>();
        assert!(
            records.contains(&"node_modules/".to_string()),
            "{records:?}"
        );
        assert!(
            records
                .iter()
                .all(|record| !record.starts_with("node_modules/pkg")),
            "{records:?}"
        );
    }

    #[test]
    fn a_tracked_file_inside_refuses() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("node_modules/keep.txt"), "tracked\n").unwrap();
        git(&root, &["add", "-f", "node_modules/keep.txt"]);
        let candidate = StripCandidate {
            relative: "node_modules".into(),
            kind: StripKind::NodeModules,
        };
        // `check-ignore` already reports a directory holding a tracked
        // file as not ignored; the index read refuses it independently.
        assert!(
            matches!(
                prove_strippable(&root, &candidate, far()),
                Err("holds_tracked" | "not_ignored")
            ),
            "a directory holding a tracked file must be refused"
        );
    }

    #[test]
    fn an_unignored_directory_refuses() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        let candidate = StripCandidate {
            relative: "node_modules".into(),
            kind: StripKind::NodeModules,
        };
        assert_eq!(
            prove_strippable(&root, &candidate, far()),
            Err("not_ignored")
        );
        // Discovery does not ask Git: it lists the name, and the proof
        // keeps it.
        let found = regenerable_candidates(&root, far()).unwrap();
        let verdicts = prove_strippable_all(&root, &found, far(), &[]);
        for (candidate, verdict) in found.iter().zip(&verdicts) {
            if candidate.relative.ends_with("node_modules") {
                assert_eq!(*verdict, Err("not_ignored"), "{candidate:?}");
            }
        }
    }

    /// Discovery runs no Git (a checkout whose Git directory is gone is
    /// still searched) and finds catalogued directories at the top level,
    /// in a sub-project and in a workspace member, without entering a
    /// catalogued directory, `.aethyme`, a symlink or anything deeper.
    #[test]
    fn discovery_reads_no_git_and_finds_nested_sub_projects() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join(".git"), "gitdir: /nonexistent/worktrees/x\n").unwrap();
        for path in [
            "node_modules/dep/node_modules/inner",
            "backend/.venv/lib",
            "backend/src",
            "apps/web/node_modules/dep",
            "apps/web/src",
            "a/b/c/node_modules/too-deep",
            ".aethyme/node_modules/x",
            "services/target/debug",
            "services/api/target/debug",
        ] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(elsewhere.path().join("node_modules/dep")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.join("linked")).unwrap();
        std::fs::write(root.join("README.md"), "x\n").unwrap();

        let found = regenerable_candidates(&root, far()).unwrap();

        let names = found
            .iter()
            .map(|candidate| (candidate.relative.as_str(), candidate.kind))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                ("apps/web/node_modules", StripKind::NodeModules),
                ("backend/.venv", StripKind::Venv),
                ("node_modules", StripKind::NodeModules),
                ("services/target", StripKind::CargoTarget),
            ]
        );
        // Without a `.git` entry the checkout is not its own Git top level.
        std::fs::remove_file(root.join(".git")).unwrap();
        assert!(regenerable_candidates(&root, far()).is_err());
    }

    /// Each discovery is counted once by lane and outcome. Mutation caught:
    /// swapping `found` and `nothing`, or not counting a failed discovery.
    #[test]
    fn discovery_outcomes_are_counted_by_lane() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            let found = regenerable_candidates(&root, far());
            note_discovery_outcome(DiscoveryLane::Closed, &found);
            note_discovery_outcome(DiscoveryLane::Idle, &Ok(Vec::new()));
            note_discovery_outcome(DiscoveryLane::Idle, &Err("no".into()));
            note_discovery_outcome(DiscoveryLane::IdleKeptSample, &Ok(Vec::new()));
        }
        let (_, counts) = recorder.totals();
        for (name, expected) in [
            ("checkout_strip_discover_closed_found", 1),
            ("checkout_strip_discover_idle_nothing", 1),
            ("checkout_strip_discover_idle_failed", 1),
            ("checkout_strip_discover_idle_kept_sample_nothing", 1),
        ] {
            assert_eq!(counts.get(name), Some(&expected), "{name}: {counts:?}");
        }
        assert!(
            !counts.contains_key("checkout_strip_discover_closed_nothing"),
            "{counts:?}"
        );
    }

    /// Two Git calls judge every candidate of a checkout, each verdict its
    /// own: ignored and untracked passes, unignored and tracked are kept.
    #[test]
    fn one_proof_judges_every_candidate_of_a_checkout() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(
            root.join(".gitignore"),
            "node_modules/\ntarget/\n!tools/node_modules/\n",
        )
        .unwrap();
        for path in ["tools/node_modules", "lib/node_modules"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
            std::fs::write(root.join(path).join(".package-lock.json"), "{}\n").unwrap();
        }
        std::fs::write(root.join("lib/node_modules/keep.js"), "tracked\n").unwrap();
        git(&root, &["add", "-f", "lib/node_modules/keep.js"]);
        let candidates = [
            "lib/node_modules",
            "node_modules",
            "packages/app/node_modules",
            "tools/node_modules",
        ]
        .map(|relative| StripCandidate {
            relative: relative.into(),
            kind: StripKind::NodeModules,
        });

        let verdicts = prove_strippable_all(&root, &candidates, far(), &[]);

        assert!(
            matches!(verdicts[0], Err("holds_tracked" | "not_ignored")),
            "{verdicts:?}"
        );
        assert_eq!(verdicts[1..], [Ok(()), Ok(()), Err("not_ignored")]);
    }

    /// Every row at a path closed or cleaned leaves exactly one judge: the
    /// newest closed row, else (all cleaned) any of them.
    #[test]
    fn exactly_one_row_judges_a_reused_path() {
        let row = |id: i64, cleanup_state: crate::SessionCleanupState| Session {
            id,
            worktree_path: "/pool/reused".into(),
            branch: format!("agent/reused-{id}"),
            origin: crate::SessionOrigin::Spawned,
            status: crate::SessionStatus::Cleaned,
            cleanup_state,
            closed_at: Some(id * 1_000),
            cleanup_completed_at: None,
            task: None,
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            accepted_session_head: None,
            accepted_integration_commit: None,
            accepted_integration_tree: None,
            accepted_queue_entry_id: None,
            accepted_at: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            exit_code: None,
            agent_identity: None,
            repository_name: None,
            tab_name: None,
            ai_provider: None,
            short_name: None,
            created_at: id * 1_000 - 500,
            updated_at: id * 1_000,
            last_activity_at: id * 1_000,
        };
        use crate::SessionCleanupState::{Cleaned, Closed};
        let all_cleaned = [row(1, Cleaned), row(2, Cleaned), row(3, Cleaned)];
        for session in &all_cleaned {
            assert!(!path_superseded_by(session, &all_cleaned), "{}", session.id);
        }
        let mixed = [
            row(1, Closed),
            row(2, Cleaned),
            row(3, Closed),
            row(4, Cleaned),
        ];
        let judges = mixed
            .iter()
            .filter(|session| !path_superseded_by(session, &mixed))
            .map(|session| session.id)
            .collect::<Vec<_>>();
        assert_eq!(judges, [3]);
        let best = mixed
            .iter()
            .reduce(|best, row| if judges_before(row, best) { row } else { best })
            .unwrap();
        assert_eq!(best.id, 3);
    }

    /// A retired checkout's tombstone is no checkout folder: the backlog
    /// (the storage ledger's checkout counts) counts neither it as a folder
    /// nor as a closed one.
    #[test]
    fn the_backlog_does_not_count_a_tombstone_as_a_checkout_folder() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let repository = base.join("repository");
        std::fs::create_dir(&repository).unwrap();
        git(&repository, &["init", "-q", "-b", "main"]);
        git(&repository, &["commit", "--allow-empty", "-qm", "initial"]);
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&repository).unwrap();
        let pool = base.join("pool");
        let live_checkout = pool.join("closed-checkout");
        std::fs::create_dir_all(live_checkout.join("node_modules")).unwrap();
        let tombstone = pool.join("retired-checkout");
        std::fs::create_dir_all(&tombstone).unwrap();
        std::fs::write(
            tombstone.join(super::super::tombstone::TOMBSTONE_FILE),
            format!("{}\n", super::super::tombstone::TOMBSTONE_HEADER),
        )
        .unwrap();
        assert!(is_backlog_tombstone(&tombstone));
        assert!(!is_backlog_tombstone(&live_checkout));
        let row = |id: i64, path: &Path| Session {
            id,
            worktree_path: path.to_string_lossy().into_owned(),
            branch: format!("agent/closed-{id}"),
            origin: crate::SessionOrigin::Spawned,
            status: crate::SessionStatus::Cleaned,
            cleanup_state: crate::SessionCleanupState::Closed,
            closed_at: Some(id * 1_000),
            cleanup_completed_at: None,
            task: None,
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            accepted_session_head: None,
            accepted_integration_commit: None,
            accepted_integration_tree: None,
            accepted_queue_entry_id: None,
            accepted_at: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            exit_code: None,
            agent_identity: None,
            repository_name: None,
            tab_name: None,
            ai_provider: None,
            short_name: None,
            created_at: id * 1_000 - 500,
            updated_at: id * 1_000,
            last_activity_at: id * 1_000,
        };
        let closed = [row(1, &live_checkout), row(2, &tombstone)];
        let mut listing = PoolListing::default();

        let backlog = broker.observe_checkout_backlog(
            &mut listing,
            &[],
            &closed,
            &BTreeSet::new(),
            far(),
            true,
        );

        assert_eq!(backlog.folders, 1, "{backlog:?}");
        assert_eq!(backlog.closed_folders, 1, "{backlog:?}");
        assert_eq!(backlog.closed_with_regenerable, 1, "{backlog:?}");
        assert!(
            tombstone
                .join(super::super::tombstone::TOMBSTONE_FILE)
                .is_file()
        );

        // The next census judges the unchanged tombstone from its identity
        // alone, and counts it the same.
        let census = |broker: &crate::Broker| {
            let recorder = crate::phase_telemetry::Recorder::default();
            let backlog = {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                broker.observe_checkout_backlog(
                    &mut PoolListing::default(),
                    &[],
                    &closed,
                    &BTreeSet::new(),
                    far(),
                    true,
                )
            };
            let (_, counts) = recorder.totals();
            (
                backlog,
                counts
                    .get("checkout_strip_backlog_tombstone_remembered")
                    .copied(),
            )
        };
        let (again, remembered) = census(&broker);
        assert_eq!(remembered, Some(1));
        assert_eq!((again.folders, again.closed_folders), (1, 1), "{again:?}");
        // Anything added beside the note changes the folder's identity: it
        // is judged in full again, and is no tombstone any more.
        std::fs::write(tombstone.join("work.txt"), "new work\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::open(&tombstone)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let (changed, remembered) = census(&broker);
        assert_eq!(remembered, None);
        assert_eq!(
            (changed.folders, changed.closed_folders),
            (2, 2),
            "{changed:?}"
        );
    }

    #[test]
    fn a_symlinked_directory_refuses() {
        let dir = checkout();
        let root = dir.path().canonicalize().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("index.js"), "x\n").unwrap();
        std::fs::remove_dir_all(root.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.join("node_modules")).unwrap();
        let candidate = StripCandidate {
            relative: "node_modules".into(),
            kind: StripKind::NodeModules,
        };
        assert_eq!(prove_strippable(&root, &candidate, far()), Err("symlink"));
        // A symlinked parent refuses the nested directory too.
        let real_packages = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(real_packages.path().join("node_modules/dep")).unwrap();
        std::fs::write(real_packages.path().join("node_modules/dep/a.js"), "x\n").unwrap();
        std::os::unix::fs::symlink(real_packages.path(), root.join("linked")).unwrap();
        let nested = StripCandidate {
            relative: "linked/node_modules".into(),
            kind: StripKind::NodeModules,
        };
        assert_eq!(prove_strippable(&root, &nested, far()), Err("symlink"));
        assert!(elsewhere.path().join("index.js").exists());
    }

    /// Every witness fails closed: a directory with the right name but not
    /// the producing tool's marker or layout is kept, with its reason.
    #[test]
    fn witnesses_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let modules = at("a/node_modules");
        std::fs::write(modules.join("index.js"), "x\n").unwrap();
        assert_eq!(
            StripKind::NodeModules.witness(&modules, &[]),
            Err("witness_missing")
        );
        std::fs::write(modules.join(".yarn-integrity"), "{}\n").unwrap();
        assert_eq!(StripKind::NodeModules.witness(&modules, &[]), Ok(()));
        let pnpm = at("b/node_modules");
        std::fs::create_dir_all(pnpm.join(".pnpm")).unwrap();
        assert_eq!(StripKind::NodeModules.witness(&pnpm, &[]), Ok(()));
        // A nested repository or submodule is never regenerable.
        std::fs::write(pnpm.join(".git"), "gitdir: elsewhere\n").unwrap();
        assert_eq!(
            StripKind::NodeModules.witness(&pnpm, &[]),
            Err("nested_repository")
        );

        let store = at(".pnpm-store");
        std::fs::create_dir_all(store.join("files")).unwrap();
        assert_eq!(
            StripKind::PnpmStore.witness(&store, &[]),
            Err("witness_missing")
        );
        std::fs::create_dir_all(store.join("v10")).unwrap();
        assert_eq!(StripKind::PnpmStore.witness(&store, &[]), Ok(()));

        let venv = at(".venv");
        std::fs::create_dir_all(venv.join("lib")).unwrap();
        assert_eq!(StripKind::Venv.witness(&venv, &[]), Err("witness_missing"));
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr\n").unwrap();
        assert_eq!(StripKind::Venv.witness(&venv, &[]), Ok(()));
        // What environment tools write is part of it.
        std::fs::write(venv.join("CACHEDIR.TAG"), "Signature: x\n").unwrap();
        std::fs::write(venv.join(".lock"), "").unwrap();
        assert_eq!(StripKind::Venv.witness(&venv, &[]), Ok(()));
        // Any other dotfile keeps it, unless the repository declared that
        // exact name; `.env` keeps it whatever else is declared.
        std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();
        assert_eq!(
            StripKind::Venv.witness(&venv, &[]),
            Err("unexpected_content")
        );
        let declared = vec![".env-check.json".to_string(), ".other".to_string()];
        assert_eq!(StripKind::Venv.witness(&venv, &declared), Ok(()));
        std::fs::write(venv.join(".env"), "TOKEN=secret\n").unwrap();
        assert_eq!(
            StripKind::Venv.witness(&venv, &declared),
            Err("unexpected_content")
        );
        assert_eq!(
            venv_unexpected_names(&venv, &declared),
            Ok(vec![".env".to_string()])
        );
        std::fs::remove_file(venv.join(".env")).unwrap();
        // A declared name that is a directory, a hidden directory, or a
        // visible file someone put there keeps it.
        std::fs::create_dir_all(venv.join(".other")).unwrap();
        assert_eq!(
            StripKind::Venv.witness(&venv, &declared),
            Err("unexpected_content")
        );
        std::fs::remove_dir_all(venv.join(".other")).unwrap();
        std::fs::create_dir_all(venv.join(".cache")).unwrap();
        assert_eq!(
            StripKind::Venv.witness(&venv, &declared),
            Err("unexpected_content")
        );
        std::fs::remove_dir_all(venv.join(".cache")).unwrap();
        std::fs::write(venv.join("notes.txt"), "mine\n").unwrap();
        assert_eq!(
            StripKind::Venv.witness(&venv, &declared),
            Err("unexpected_content")
        );

        let target = at("target");
        std::fs::write(target.join("CACHEDIR.TAG"), "not a cache tag\n").unwrap();
        assert_eq!(
            StripKind::CargoTarget.witness(&target, &[]),
            Err("witness_missing")
        );
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# cargo\n",
        )
        .unwrap();
        assert_eq!(StripKind::CargoTarget.witness(&target, &[]), Ok(()));
        assert_eq!(StripKind::for_name("build"), None);
        assert_eq!(strip_backoff_delay_ms(1), 5 * 60_000);
        assert_eq!(strip_backoff_delay_ms(2), 10 * 60_000);
        assert_eq!(strip_backoff_delay_ms(40), 4 * 3_600_000);
        assert_eq!(StripKind::for_name("dist"), None);
    }

    const PNPM_SHIM: &str = "#!/bin/sh\nexport NODE_PATH=\"/r/node_modules/.pnpm/tsx@4/node_modules/tsx/node_modules\"\nexec node \"$@\"\n";

    /// A member `node_modules` with a store link, a scope of links and a
    /// pnpm shim that no root `.bin` holds.
    fn pnpm_member_fixture(root: &Path) -> std::path::PathBuf {
        let member = root.join("packages/ui/node_modules");
        std::fs::create_dir_all(member.join(".bin")).unwrap();
        std::fs::create_dir_all(member.join("@types")).unwrap();
        std::os::unix::fs::symlink(
            "../../../node_modules/.pnpm/react@19.2.8/node_modules/react",
            member.join("react"),
        )
        .unwrap();
        std::os::unix::fs::symlink("../../ui-kit", member.join("@types/ui-kit")).unwrap();
        std::fs::write(member.join(".bin/tsx"), PNPM_SHIM).unwrap();
        member
    }

    /// A pnpm workspace member's `node_modules` passes as that tool's
    /// output by its shims' signature, with no root `.bin` at all (the root
    /// may already be stripped); the checkout's own top-level one never
    /// does without its marker.
    #[test]
    fn a_pnpm_workspace_members_node_modules_is_proved_by_shim_signature() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let member = pnpm_member_fixture(&root);
        let candidate = |relative: &str| StripCandidate {
            relative: relative.into(),
            kind: StripKind::NodeModules,
        };
        assert!(!root.join("node_modules").exists());
        assert!(pnpm_member_node_modules(&member));
        assert_eq!(
            prove_on_disk(&root, &candidate("packages/ui/node_modules"), &[]),
            Ok(())
        );

        let top = root.join("node_modules");
        std::fs::create_dir_all(&top).unwrap();
        std::os::unix::fs::symlink(".pnpm/react@19.2.8/node_modules/react", top.join("react"))
            .unwrap();
        assert_eq!(
            prove_on_disk(&root, &candidate("node_modules"), &[]),
            Err("witness_missing")
        );

        // Links that never point into a pnpm store are not enough.
        let plain = root.join("tools/x/node_modules");
        std::fs::create_dir_all(&plain).unwrap();
        std::os::unix::fs::symlink("../../../elsewhere", plain.join("dep")).unwrap();
        assert!(!pnpm_member_node_modules(&plain));
    }

    /// A regular `.bin` file is a shim only with the `#!` start, the pnpm
    /// store named inside and at most 64 KiB.
    #[test]
    fn a_bin_file_that_is_not_a_pnpm_shim_keeps_the_member() {
        let dir = tempfile::tempdir().unwrap();
        let member = pnpm_member_fixture(&dir.path().canonicalize().unwrap());
        let bin = member.join(".bin");
        std::fs::write(bin.join("own"), "#!/bin/sh\necho mine\n").unwrap();
        assert!(!pnpm_member_node_modules(&member), "no .pnpm reference");
        std::fs::write(bin.join("own"), "node_modules/.pnpm/x\n").unwrap();
        assert!(!pnpm_member_node_modules(&member), "no #! start");
        let padding = "#".repeat(PNPM_BIN_SHIM_MAX_BYTES as usize);
        std::fs::write(bin.join("own"), format!("{PNPM_SHIM}{padding}")).unwrap();
        assert!(!pnpm_member_node_modules(&member), "over 64 KiB");
        std::fs::write(bin.join("own"), "@ECHO off\r\n").unwrap();
        assert!(!pnpm_member_node_modules(&member), "unsigned file");
        std::fs::remove_file(bin.join("own")).unwrap();
        assert!(pnpm_member_node_modules(&member));
        // The Windows shim of the same tool passes.
        std::fs::write(
            bin.join("tsx.cmd"),
            "@ECHO off\r\nSET NODE_PATH=C:\\r\\node_modules\\.pnpm\\tsx@4\\node_modules\r\n",
        )
        .unwrap();
        assert!(pnpm_member_node_modules(&member));
        // `@SETLOCAL` also starts a `.cmd` shim.
        std::fs::write(
            bin.join("tsx.cmd"),
            "@SETLOCAL\r\nSET NODE_PATH=C:\\r\\node_modules\\.pnpm\\tsx@4\r\n",
        )
        .unwrap();
        assert!(pnpm_member_node_modules(&member));
        // The `.cmd` start is gated on the name: a `.cmd` that starts `#!`
        // and a non-`.cmd` file that starts `@ECHO off` are both refused.
        std::fs::write(bin.join("tsx.cmd"), PNPM_SHIM).unwrap();
        assert!(!pnpm_member_node_modules(&member), "#! in a .cmd");
        std::fs::write(
            bin.join("tsx.cmd"),
            "@ECHO off\r\nSET NODE_PATH=C:\\r\\node_modules\\.pnpm\\tsx@4\r\n",
        )
        .unwrap();
        std::fs::write(
            bin.join("other"),
            "@ECHO off\r\nSET NODE_PATH=C:\\r\\node_modules\\.pnpm\\tsx@4\r\n",
        )
        .unwrap();
        assert!(!pnpm_member_node_modules(&member), "@ECHO off, no .cmd");
        std::fs::remove_file(bin.join("other")).unwrap();
        assert!(pnpm_member_node_modules(&member));
        // A link is never read through.
        let outside = member.parent().unwrap().join("real-shim");
        std::fs::write(&outside, PNPM_SHIM).unwrap();
        assert!(read_shim_bounded(&outside).is_some());
        std::os::unix::fs::symlink(&outside, member.join("shim-link")).unwrap();
        assert!(read_shim_bounded(&member.join("shim-link")).is_none());
    }

    /// Tool caches are allowed at the top level of a member; any other
    /// directory or file is not.
    #[test]
    fn a_member_may_hold_tool_caches_and_nothing_else_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let member = pnpm_member_fixture(&dir.path().canonicalize().unwrap());
        for cache in [".vite", ".vite-temp", ".cache"] {
            std::fs::create_dir_all(member.join(cache)).unwrap();
            // Not entered: what a cache holds does not matter.
            std::fs::write(member.join(cache).join("deps.json"), "{}\n").unwrap();
            assert!(pnpm_member_node_modules(&member), "{cache}");
        }
        std::fs::create_dir_all(member.join(".other")).unwrap();
        assert!(!pnpm_member_node_modules(&member));
        std::fs::remove_dir_all(member.join(".other")).unwrap();
        std::fs::write(member.join(".vite-file"), "x\n").unwrap();
        assert!(!pnpm_member_node_modules(&member));
        std::fs::remove_file(member.join(".vite-file")).unwrap();
        std::fs::write(member.join("notes.txt"), "mine\n").unwrap();
        assert!(!pnpm_member_node_modules(&member));
        std::fs::remove_file(member.join("notes.txt")).unwrap();
        std::fs::write(member.join("@types/own.d.ts"), "x\n").unwrap();
        assert!(!pnpm_member_node_modules(&member));
        std::fs::remove_file(member.join("@types/own.d.ts")).unwrap();
        assert!(pnpm_member_node_modules(&member));
    }
}

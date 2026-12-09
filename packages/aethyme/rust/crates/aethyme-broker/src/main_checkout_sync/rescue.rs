//! `aethyme broker advanced main-checkout rescue`: unstick a primary checkout
//! that the sync holds forever, without losing anything.
//!
//! On 2026-12-08 Mockup's primary checkout had sat 16,910 commits behind its
//! default branch for a month, with two local commits and about 60 dirty or
//! untracked files, so every fast-forward attempt held. The recovery was done
//! by hand; this module is that recovery as one command.
//!
//! A plan (the default) reads and prints. `--apply` then, in this order:
//!
//! 1. takes the move marker the sync itself uses ([`write_marker_new`]), so a
//!    concurrent sync, or a second rescue, finds a move in progress;
//! 2. snapshots HEAD, the staged state and every unstaged and untracked
//!    (non-ignored) file into one commit, using private index files only: the
//!    real index is read and never written;
//! 3. points `refs/heads/rescue/main-checkout-<UTC date>-<head7>` at it;
//! 4. verifies that the snapshot tree is the working tree (zero difference),
//!    and refuses, leaving nothing behind, on any;
//! 5. writes `.git/aethyme-rescue/<name>.bundle` and `git bundle verify`s it;
//! 6. resets the checkout to the already-fetched upstream default branch
//!    (fetching only with `--fetch`);
//! 7. removes an untracked file only when the snapshot holds that exact path
//!    with that exact content; everything else stays;
//! 8. records the outcome in the main-checkout sync state.
//!
//! It refuses when the checkout is not on the default branch, when an
//! adopted session is in use on it, when a merge, rebase, cherry-pick,
//! revert or bisect is in progress, when an unresolved move marker exists, or
//! when the snapshot cannot be verified. It never pushes, never deletes an
//! ignored file, and never touches the broker's own state under `.aethyme/`:
//! untracked files there are neither saved nor removed.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;

use serde::Serialize;

use super::*;
use crate::git::{GitError, SnapshotGitCall, run_snapshot_git};

/// Version of the JSON report shape.
pub(crate) const REPORT_SCHEMA: u32 = 1;
/// Paths or commits a report lists per category, at most.
const LIST_CAP: usize = 20;
/// Directory under the git common directory that holds the bundles.
const RESCUE_DIR: &str = "aethyme-rescue";
/// Untracked content above this is refused: the bundle would carry it.
const UNTRACKED_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Largest paths a `snapshot_too_large` refusal names.
const LARGEST_NAMED: usize = 5;
/// Branch-name suffixes tried when a rescue branch of that name exists.
const NAME_ATTEMPTS: usize = 100;

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "aethyme"),
    ("GIT_AUTHOR_EMAIL", "aethyme@localhost"),
    ("GIT_COMMITTER_NAME", "aethyme"),
    ("GIT_COMMITTER_EMAIL", "aethyme@localhost"),
];

/// What the command was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Request {
    /// Execute; without it nothing is changed.
    pub(crate) apply: bool,
    /// Fetch the default branch first. Only with `apply`.
    pub(crate) fetch: bool,
}

/// Points where a test can change the checkout, as a concurrent writer would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The snapshot commit exists; it has not been verified.
    AfterSnapshot,
    /// The snapshot is verified and the bundle written; the final check has
    /// not run.
    AfterBundle,
    /// The final check passed; the checkout has not moved.
    BeforeReset,
}

/// Why nothing was done (or what stopped the rescue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refusal {
    /// Stable machine-readable class.
    pub(crate) reason: &'static str,
    pub(crate) message: String,
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl From<GitError> for Refusal {
    fn from(error: GitError) -> Self {
        Self::new("git_failed", first_line(&error))
    }
}

impl From<std::io::Error> for Refusal {
    fn from(error: std::io::Error) -> Self {
        Self::new("io_failed", error.to_string())
    }
}

type Outcome<T> = Result<T, Refusal>;

/// A capped list of paths (or commit lines) with its true size.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Listed {
    pub(crate) count: u64,
    pub(crate) paths: Vec<String>,
    pub(crate) omitted: u64,
}

impl Listed {
    fn of(items: &[String]) -> Self {
        Self {
            count: items.len() as u64,
            paths: items.iter().take(LIST_CAP).cloned().collect(),
            omitted: items.len().saturating_sub(LIST_CAP) as u64,
        }
    }
}

/// What the rescue saves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Saves {
    /// Commits of the checkout that its upstream does not contain
    /// (`<short sha> <subject>`).
    pub(crate) local_commits: Listed,
    /// Paths with a staged change.
    pub(crate) staged: Listed,
    /// Paths with an unstaged change.
    pub(crate) unstaged: Listed,
    /// Untracked, non-ignored files.
    pub(crate) untracked: Listed,
}

/// What the rescue names and writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Rescued {
    pub(crate) branch: Option<String>,
    pub(crate) reference: Option<String>,
    pub(crate) bundle: Option<String>,
    pub(crate) snapshot_commit: Option<String>,
    pub(crate) snapshot_tree: Option<String>,
}

/// The stable report of one run, `--json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RescueReport {
    pub(crate) schema_version: u32,
    /// `plan` or `apply`.
    pub(crate) mode: &'static str,
    /// `planned`, `rescued`, `refused` or `interrupted`.
    pub(crate) outcome: &'static str,
    pub(crate) refusal: Option<Refusal>,
    pub(crate) checkout: String,
    pub(crate) branch: Option<String>,
    pub(crate) upstream_ref: Option<String>,
    pub(crate) head: Option<String>,
    pub(crate) upstream_head: Option<String>,
    /// Upstream commits the checkout lacks.
    pub(crate) behind: Option<u64>,
    /// Checkout commits the upstream lacks.
    pub(crate) ahead: Option<u64>,
    pub(crate) fetched: bool,
    pub(crate) saves: Saves,
    /// Untracked entries under `.aethyme/` (and the broker's own files):
    /// neither saved nor removed.
    pub(crate) runtime_state_untouched: u64,
    pub(crate) rescue: Rescued,
    /// The commit the checkout stands on after the rescue.
    pub(crate) moved_to: Option<String>,
    /// Untracked files removed because the snapshot holds them exactly.
    pub(crate) removed_untracked: u64,
    /// Saved untracked files left in place because they changed or are not
    /// a plain file.
    pub(crate) kept_untracked: Listed,
    /// How to get anything back, and the push command (never run).
    pub(crate) recovery: Vec<String>,
    pub(crate) notes: Vec<String>,
}

impl RescueReport {
    fn new(main_root: &Path, apply: bool) -> Self {
        Self {
            schema_version: REPORT_SCHEMA,
            mode: if apply { "apply" } else { "plan" },
            outcome: "planned",
            refusal: None,
            checkout: main_root.to_string_lossy().into_owned(),
            branch: None,
            upstream_ref: None,
            head: None,
            upstream_head: None,
            behind: None,
            ahead: None,
            fetched: false,
            saves: Saves::default(),
            runtime_state_untouched: 0,
            rescue: Rescued::default(),
            moved_to: None,
            removed_untracked: 0,
            kept_untracked: Listed::default(),
            recovery: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn refused(mut self, refusal: Refusal) -> Self {
        self.outcome = "refused";
        self.refusal = Some(refusal);
        self
    }
}

/// The stable process exit code of a finished report.
pub(crate) fn exit_code(report: &RescueReport) -> u8 {
    match report.outcome {
        "refused" => crate::exit_status::REFUSED,
        "interrupted" => crate::exit_status::FAILED,
        _ => crate::exit_status::SUCCESS,
    }
}

/// Everything a plan reads, once.
struct Inspection {
    branch: String,
    upstream_ref: String,
    upstream_commit: String,
    head: String,
    behind: u64,
    ahead: u64,
    staged: Vec<String>,
    unstaged: Vec<String>,
    /// Untracked, non-ignored, outside `.aethyme/`: saved.
    saved_untracked: Vec<String>,
    runtime_untracked: u64,
    commits: Vec<String>,
    /// Short branch name of the rescue, `rescue/main-checkout-…`.
    name: String,
    fetched: bool,
}

/// The parsed `status --porcelain=v1 -z`.
#[derive(Debug, Default)]
struct Status {
    staged: Vec<String>,
    unstaged: Vec<String>,
    untracked: Vec<String>,
    unmerged: Vec<String>,
}

fn parse_status(bytes: &[u8]) -> Outcome<Status> {
    let mut status = Status::default();
    let mut fields = bytes.split(|byte| *byte == 0).filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            return Err(Refusal::new("inspection_failed", "unreadable git status"));
        }
        let (x, y) = (field[0], field[1]);
        let path = std::str::from_utf8(&field[3..])
            .map_err(|_| {
                Refusal::new(
                    "unsupported_path",
                    "a path name is not valid UTF-8, which this command does not handle",
                )
            })?
            .to_string();
        // A rename or copy carries its origin as the next field.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            fields.next();
        }
        match (x, y) {
            (b'?', b'?') => status.untracked.push(path),
            (b'!', b'!') => {}
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => status.unmerged.push(path),
            _ => {
                if x != b' ' {
                    status.staged.push(path.clone());
                }
                if y != b' ' {
                    status.unstaged.push(path);
                }
            }
        }
    }
    Ok(status)
}

/// Untracked entries the rescue never saves or removes: the broker's own
/// state and anything else under `.aethyme/`.
fn is_runtime_untracked(path: &str) -> bool {
    path == ".aethyme" || path.starts_with(".aethyme/") || is_broker_owned_path(path)
}

/// Private temp files (indexes, pathspec lists) under the common directory,
/// removed with their `.lock` siblings on every exit.
struct Ctx<'a> {
    folder: &'a Path,
    common: PathBuf,
    index_dir: PathBuf,
    temp: RefCell<Vec<PathBuf>>,
}

impl<'a> Ctx<'a> {
    fn new(checkout: &GitRepo, folder: &'a Path) -> Outcome<Self> {
        let common = checkout.git_common_dir()?;
        let index_dir = common.join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir)?;
        Ok(Self {
            folder,
            common,
            index_dir,
            temp: RefCell::new(Vec::new()),
        })
    }

    fn private_path(&self, stem: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = self.index_dir.join(format!(
            "{stem}-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        self.temp.borrow_mut().push(path.clone());
        path
    }

    fn call(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
        env: &[(&str, &OsStr)],
    ) -> Outcome<std::process::Output> {
        Ok(run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.folder,
                env,
                index,
                stdin,
                owned_group,
            },
            args,
        )?)
    }

    /// Stdout of a command that must succeed.
    fn bytes(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
    ) -> Outcome<Vec<u8>> {
        let output = self.call(args, index, stdin, owned_group, &[])?;
        if !output.status.success() {
            return Err(Refusal::new(
                "git_failed",
                format!(
                    "git {} failed: {}",
                    args.iter()
                        .find(|arg| !arg.starts_with('-'))
                        .copied()
                        .unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .next()
                        .unwrap_or("")
                ),
            ));
        }
        Ok(output.stdout)
    }

    fn text(&self, args: &[&str], index: Option<&Path>) -> Outcome<String> {
        Ok(
            String::from_utf8_lossy(&self.bytes(args, index, None, false)?)
                .trim()
                .to_string(),
        )
    }

    fn ref_exists(&self, reference: &str) -> Outcome<bool> {
        let output = self.call(
            &["rev-parse", "--verify", "--quiet", reference],
            None,
            None,
            false,
            &[],
        )?;
        Ok(output.status.success())
    }

    fn commit(&self, tree: &str, parent: &str, message: &str) -> Outcome<String> {
        let env: Vec<(&str, &OsStr)> = IDENTITY
            .iter()
            .map(|(key, value)| (*key, OsStr::new(*value)))
            .collect();
        let output = self.call(
            &[
                "commit-tree",
                tree,
                "--no-gpg-sign",
                "-p",
                parent,
                "-m",
                message,
            ],
            None,
            None,
            false,
            &env,
        )?;
        if !output.status.success() {
            return Err(Refusal::new(
                "git_failed",
                format!(
                    "git commit-tree failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

impl Drop for Ctx<'_> {
    fn drop(&mut self) {
        for path in self.temp.borrow().iter() {
            std::fs::remove_file(path).ok();
            let mut lock = path.as_os_str().to_owned();
            lock.push(".lock");
            std::fs::remove_file(PathBuf::from(lock)).ok();
        }
    }
}

/// Run the rescue: a plan, or with `request.apply` the whole sequence.
pub(crate) fn rescue(main_root: &Path, request: Request) -> RescueReport {
    rescue_with(main_root, request, &mut |_| {})
}

/// [`rescue`] with the test hook that runs at each [`Stage`].
pub(crate) fn rescue_with(
    main_root: &Path,
    request: Request,
    hook: &mut dyn FnMut(Stage),
) -> RescueReport {
    let mut report = RescueReport::new(main_root, request.apply);
    let checkout = match GitRepo::discover(main_root) {
        Ok(checkout) => checkout,
        Err(error) => {
            return finish(report.refused(Refusal::new(
                "inspection_failed",
                format!("not a git checkout: {}", first_line(&error)),
            )));
        }
    };
    let ctx = match Ctx::new(&checkout, main_root) {
        Ok(ctx) => ctx,
        Err(refusal) => return finish(report.refused(refusal)),
    };
    let mut inspection = match inspect(&checkout, &ctx, main_root, request.fetch, false) {
        Ok(inspection) => inspection,
        Err(refusal) => return finish(report.refused(refusal)),
    };
    fill_plan(&mut report, &inspection);
    if !request.apply {
        report.outcome = "planned";
        return finish(report);
    }

    // Take the sync's own move marker, then look again: what the first
    // inspection saw may have changed before the marker was held.
    let marker = MoveMarker {
        schema_version: 1,
        branch: inspection.branch.clone(),
        from: inspection.head.clone(),
        to: inspection.upstream_commit.clone(),
        started_at: crate::clock::epoch_ms(),
        pid: std::process::id(),
    };
    match write_marker_new(main_root, &marker) {
        Ok(true) => {}
        Ok(false) => {
            return finish(report.refused(Refusal::new(
                "move_in_progress",
                "another main-checkout move holds its marker",
            )));
        }
        Err(error) => {
            return finish(report.refused(Refusal::new(
                "io_failed",
                format!("could not write the move marker: {error}"),
            )));
        }
    }
    let fetched = inspection.fetched;
    inspection = match inspect(&checkout, &ctx, main_root, false, true) {
        Ok(mut again) => {
            again.fetched = fetched;
            again
        }
        Err(refusal) => {
            clear_marker(main_root);
            return finish(report.refused(refusal));
        }
    };
    if inspection.head != marker.from || inspection.upstream_commit != marker.to {
        clear_marker(main_root);
        return finish(report.refused(Refusal::new(
            "changed_during_preflight",
            "the checkout or its upstream moved while the rescue started; run it again",
        )));
    }
    fill_plan(&mut report, &inspection);
    apply(&checkout, &ctx, main_root, &inspection, report, hook)
}

/// The report's observed and planned fields, from one inspection.
fn fill_plan(report: &mut RescueReport, inspection: &Inspection) {
    report.branch = Some(inspection.branch.clone());
    report.upstream_ref = Some(inspection.upstream_ref.clone());
    report.head = Some(inspection.head.clone());
    report.upstream_head = Some(inspection.upstream_commit.clone());
    report.behind = Some(inspection.behind);
    report.ahead = Some(inspection.ahead);
    report.fetched = inspection.fetched;
    report.saves = Saves {
        local_commits: Listed {
            count: inspection.ahead,
            paths: inspection.commits.iter().take(LIST_CAP).cloned().collect(),
            omitted: inspection.ahead.saturating_sub(LIST_CAP as u64),
        },
        staged: Listed::of(&inspection.staged),
        unstaged: Listed::of(&inspection.unstaged),
        untracked: Listed::of(&inspection.saved_untracked),
    };
    report.runtime_state_untouched = inspection.runtime_untracked;
    report.rescue = Rescued {
        branch: Some(inspection.name.clone()),
        reference: Some(format!("refs/heads/{}", inspection.name)),
        ..Rescued::default()
    };
}

/// Count the run in the phase metrics and attach its sizes, never its paths.
fn finish(mut report: RescueReport) -> RescueReport {
    let counter = match (report.mode, report.outcome) {
        ("plan", "planned") => "main_checkout_rescue_planned",
        (_, "rescued") => "main_checkout_rescue_applied",
        (_, "interrupted") => "main_checkout_rescue_interrupted",
        _ => "main_checkout_rescue_refused",
    };
    crate::phase_telemetry::add(counter, Duration::ZERO);
    add_count(
        "main_checkout_rescue_saved_commits",
        report.saves.local_commits.count,
    );
    add_count(
        "main_checkout_rescue_saved_staged",
        report.saves.staged.count,
    );
    add_count(
        "main_checkout_rescue_saved_unstaged",
        report.saves.unstaged.count,
    );
    add_count(
        "main_checkout_rescue_saved_untracked",
        report.saves.untracked.count,
    );
    add_count(
        "main_checkout_rescue_removed_untracked",
        report.removed_untracked,
    );
    add_count(
        "main_checkout_rescue_kept_untracked",
        report.kept_untracked.count,
    );
    crate::phase_telemetry::attach(
        "main_checkout_rescue",
        serde_json::json!({
            "mode": report.mode,
            "outcome": report.outcome,
            "refusal": report.refusal.as_ref().map(|refusal| refusal.reason),
            "behind": report.behind,
            "ahead": report.ahead,
            "fetched": report.fetched,
            "saved_commits": report.saves.local_commits.count,
            "saved_staged": report.saves.staged.count,
            "saved_unstaged": report.saves.unstaged.count,
            "saved_untracked": report.saves.untracked.count,
            "removed_untracked": report.removed_untracked,
            "kept_untracked": report.kept_untracked.count,
            "runtime_state_untouched": report.runtime_state_untouched,
        }),
    );
    if report.mode == "plan" || report.outcome == "refused" {
        report.recovery.clear();
    }
    report
}

/// Read everything the rescue decides on. Refuses on any condition under
/// which moving the checkout is not this command's decision. `holding_marker`
/// is true once this process owns the move marker.
fn inspect(
    checkout: &GitRepo,
    ctx: &Ctx<'_>,
    main_root: &Path,
    fetch: bool,
    holding_marker: bool,
) -> Outcome<Inspection> {
    let branch = checkout.current_branch().map_err(|error| {
        Refusal::new(
            "inspection_failed",
            format!(
                "could not determine the current branch: {}",
                first_line(&error)
            ),
        )
    })?;
    if branch == "HEAD" {
        return Err(Refusal::new(
            "not_on_default_branch",
            "the checkout is detached; switch it to the default branch first",
        ));
    }
    match checkout.in_progress_operation() {
        Ok(None) => {}
        Ok(Some(operation)) => {
            return Err(Refusal::new("operation_in_progress", operation));
        }
        Err(_) => {
            return Err(Refusal::new(
                "inspection_failed",
                "could not verify that no Git operation is in progress",
            ));
        }
    }
    match adopted_session_hold(main_root) {
        Ok(None) => {}
        Ok(Some(in_use)) => {
            return Err(Refusal::new(
                "live_session",
                format!(
                    "live broker session {} works in this checkout ({}); finish it first",
                    in_use.session_id, in_use.why
                ),
            ));
        }
        Err(()) => {
            return Err(Refusal::new(
                "inspection_failed",
                "could not verify that no live broker session works in this checkout",
            ));
        }
    }
    if !holding_marker {
        match read_marker(main_root) {
            Ok(None) => {}
            Ok(Some(marker)) => {
                return Err(Refusal::new(
                    "interrupted",
                    format!(
                        "a main-checkout move of {} from {} to {} is unresolved ({}); resolve it first",
                        marker.branch,
                        marker.from,
                        marker.to,
                        marker_path(main_root).display()
                    ),
                ));
            }
            Err(error) => return Err(Refusal::new("interrupted", error)),
        }
    }
    let Some((upstream_ref, _)) = checkout.tracking_upstream() else {
        return Err(Refusal::new(
            "no_upstream",
            "the checkout branch tracks no upstream to move to",
        ));
    };
    let default_ref = checkout
        .upstream_default()
        .map_or_else(|| upstream_ref.clone(), |(reference, _)| reference);
    let default_branch = default_ref
        .split_once('/')
        .map_or(default_ref.as_str(), |(_, branch)| branch)
        .to_string();
    if default_ref != upstream_ref || branch != default_branch {
        return Err(Refusal::new(
            "not_on_default_branch",
            format!(
                "the checkout is on {branch} (tracking {upstream_ref}), not on the default branch {default_ref}"
            ),
        ));
    }
    let mut fetched = false;
    if fetch {
        let Some(default) = crate::session_push::tracked_default(checkout) else {
            return Err(Refusal::new(
                "fetch_failed",
                "the default branch has no remote to fetch from",
            ));
        };
        checkout
            .fetch_default_branch_for_sync(
                &default.remote,
                &default.branch,
                crate::git::git_timeout().min(FETCH_BUDGET_MAX),
            )
            .map_err(|error| Refusal::new("fetch_failed", first_line(&error)))?;
        fetched = true;
    }
    let Some((_, upstream_commit)) = checkout.tracking_upstream() else {
        return Err(Refusal::new(
            "no_upstream",
            "the checkout branch tracks no upstream to move to",
        ));
    };
    let head = checkout.head_commit()?;
    let behind = checkout
        .commit_count_between(&head, &upstream_commit)
        .map_err(|error| Refusal::new("inspection_failed", first_line(&error)))?;
    let ahead = checkout
        .commit_count_between(&upstream_commit, &head)
        .map_err(|error| Refusal::new("inspection_failed", first_line(&error)))?;
    if checkout.has_hidden_index_entries().unwrap_or(true) {
        return Err(Refusal::new(
            "hidden_local_state",
            "the index has assume-unchanged, skip-worktree or sparse entries, whose changes a snapshot would miss",
        ));
    }
    let status = parse_status(&checkout.status_entries_under(".")?)?;
    if !status.unmerged.is_empty() {
        return Err(Refusal::new(
            "unmerged_paths",
            format!(
                "the index has unmerged paths: {}",
                status
                    .unmerged
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let (mut staged, mut unstaged) = (status.staged, status.unstaged);
    for path in staged.iter().chain(unstaged.iter()) {
        changed.insert(path.clone());
    }
    if let Some(path) = changed.iter().find(|path| is_broker_owned_path(path)) {
        return Err(Refusal::new(
            "runtime_state_tracked",
            format!("a tracked broker runtime path is modified: {path}"),
        ));
    }
    staged.sort();
    unstaged.sort();
    let mut saved_untracked = Vec::new();
    let mut runtime_untracked = 0_u64;
    for path in status.untracked {
        if path.ends_with('/') {
            return Err(Refusal::new(
                "nested_repository",
                format!("{path} is a nested repository, whose files a snapshot would not hold"),
            ));
        }
        if is_runtime_untracked(&path) {
            runtime_untracked += 1;
        } else {
            saved_untracked.push(path);
        }
    }
    saved_untracked.sort();
    refuse_oversized(main_root, &saved_untracked)?;
    if ahead == 0 && staged.is_empty() && unstaged.is_empty() && saved_untracked.is_empty() {
        return Err(Refusal::new(
            "nothing_to_rescue",
            "the checkout has no commits or local changes of its own to save; `aethyme broker sync` moves it",
        ));
    }
    // `reset --hard` writes every path the move adds. A file already there
    // that the snapshot does not hold (an ignored one, or one under
    // `.aethyme/`) would be overwritten, and ignored files are never deleted.
    let captured: HashSet<&str> = changed
        .iter()
        .map(String::as_str)
        .chain(saved_untracked.iter().map(String::as_str))
        .collect();
    let in_the_way: Vec<String> = checkout
        .changed_between_with_status(&head, &upstream_commit)
        .map(|changes| ignored_collisions(main_root, &changes))?
        .into_iter()
        .filter(|path| !captured.contains(path.as_str()))
        .collect();
    if !in_the_way.is_empty() {
        return Err(Refusal::new(
            "ignored_file_in_the_way",
            format!(
                "files a rescue does not save sit where the upstream writes: {}; move them aside first",
                in_the_way
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let commits = if ahead == 0 {
        Vec::new()
    } else {
        let range = format!("{upstream_commit}..{head}");
        let max_count = format!("--max-count={LIST_CAP}");
        ctx.text(&["log", "--format=%h %s", &max_count, &range], None)?
            .lines()
            .map(str::to_string)
            .collect()
    };
    let name = pick_name(ctx, &head)?;
    Ok(Inspection {
        branch,
        upstream_ref,
        upstream_commit,
        head,
        behind,
        ahead,
        staged,
        unstaged,
        saved_untracked,
        runtime_untracked,
        commits,
        name,
        fetched,
    })
}

fn refuse_oversized(main_root: &Path, untracked: &[String]) -> Outcome<()> {
    let mut total = 0_u64;
    let mut sizes: Vec<(u64, &str)> = Vec::new();
    for path in untracked {
        if let Ok(metadata) = std::fs::symlink_metadata(main_root.join(path))
            && metadata.is_file()
        {
            total = total.saturating_add(metadata.len());
            sizes.push((metadata.len(), path));
        }
    }
    if total <= UNTRACKED_MAX_BYTES {
        return Ok(());
    }
    sizes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let largest = sizes
        .iter()
        .take(LARGEST_NAMED)
        .map(|(size, path)| format!("{path} ({size} bytes)"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(Refusal::new(
        "snapshot_too_large",
        format!(
            "untracked files hold {total} bytes, over the {UNTRACKED_MAX_BYTES} byte limit; largest: {largest}"
        ),
    ))
}

/// `rescue/main-checkout-<UTC date>-<head7>`, with a numeric suffix when the
/// branch exists already.
fn pick_name(ctx: &Ctx<'_>, head: &str) -> Outcome<String> {
    let date = crate::audit::format_utc_ms(crate::clock::epoch_ms())
        .chars()
        .take(10)
        .filter(char::is_ascii_digit)
        .collect::<String>();
    let base = format!(
        "rescue/main-checkout-{date}-{}",
        head.chars().take(7).collect::<String>()
    );
    for attempt in 0..NAME_ATTEMPTS {
        let candidate = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}-{attempt}")
        };
        if !ctx.ref_exists(&format!("refs/heads/{candidate}"))? {
            return Ok(candidate);
        }
    }
    Err(Refusal::new(
        "git_failed",
        format!("{NAME_ATTEMPTS} rescue branches named {base} exist already"),
    ))
}

/// The private index and the commit built from it.
struct Snapshot {
    commit: String,
    tree: String,
    index: PathBuf,
}

/// Copy the real index so Git re-reads what its stat data cannot vouch for:
/// with the original's timestamp where the file system keeps real inode
/// change times, else stamped so every entry is racily clean.
fn copy_index(folder: &Path, real: &Path, copy: &Path) -> Outcome<()> {
    if crate::git::filesystem_keeps_ctime_and_inode(folder)
        && crate::git::copy_index_with_its_timestamp(real, copy).is_ok()
    {
        return Ok(());
    }
    std::fs::copy(real, copy)?;
    let stamp = std::time::UNIX_EPOCH + Duration::from_secs(1);
    std::fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(stamp)?;
    if std::fs::metadata(copy)?.modified()? > stamp {
        return Err(Refusal::new(
            "io_failed",
            "the index copy's racy timestamp was not kept",
        ));
    }
    Ok(())
}

/// One commit holding HEAD plus the staged, unstaged and untracked state.
/// Private index files only: the real index is read, never written.
fn snapshot(ctx: &Ctx<'_>, inspection: &Inspection) -> Outcome<Snapshot> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_snapshot");
    let git_dir = crate::git::checked_worktree_git_dir(ctx.folder)?
        .ok_or_else(|| Refusal::new("inspection_failed", "the checkout has no git directory"))?;
    let real = git_dir.join("index");
    let index = ctx.private_path("rescue-snapshot");
    copy_index(ctx.folder, &real, &index)?;
    // Tracked files at their working state (modifications and deletions).
    ctx.bytes(&["add", "-u"], Some(&index), None, true)?;
    // Untracked, non-ignored files outside `.aethyme/`.
    if !inspection.saved_untracked.is_empty() {
        let mut list = Vec::new();
        for path in &inspection.saved_untracked {
            list.extend_from_slice(path.as_bytes());
            list.push(0);
        }
        let file = ctx.private_path("rescue-pathspec");
        std::fs::write(&file, &list)?;
        let argument = format!("--pathspec-from-file={}", file.display());
        ctx.bytes(
            &[
                "--literal-pathspecs",
                "add",
                "-A",
                &argument,
                "--pathspec-file-nul",
            ],
            Some(&index),
            None,
            true,
        )?;
    }
    let tree = ctx.text(&["write-tree"], Some(&index))?;
    // The staged state, when it is neither HEAD nor the final state, is the
    // snapshot's parent so it can be recovered on its own.
    let head_tree = ctx.text(
        &["rev-parse", &format!("{}^{{tree}}", inspection.head)],
        None,
    )?;
    let staged_copy = ctx.private_path("rescue-staged");
    std::fs::copy(&real, &staged_copy)?;
    let staged_tree = ctx.text(&["write-tree"], Some(&staged_copy))?;
    let mut parent = inspection.head.clone();
    if staged_tree != head_tree && staged_tree != tree {
        parent = ctx.commit(
            &staged_tree,
            &inspection.head,
            "aethyme main-checkout rescue: staged state",
        )?;
    }
    let message = format!(
        "aethyme main-checkout rescue: working tree snapshot\n\n\
         head: {}\n\
         branch: {}\n\
         upstream: {} @ {}\n\
         created_at: {}\n\
         saved: local_commits={} staged={} unstaged={} untracked={}\n",
        inspection.head,
        inspection.branch,
        inspection.upstream_ref,
        inspection.upstream_commit,
        crate::audit::format_utc_ms(crate::clock::epoch_ms()),
        inspection.ahead,
        inspection.staged.len(),
        inspection.unstaged.len(),
        inspection.saved_untracked.len(),
    );
    let commit = ctx.commit(&tree, &parent, &message)?;
    Ok(Snapshot {
        commit,
        tree,
        index,
    })
}

/// The snapshot tree is the working tree: the private index (which wrote the
/// snapshot) agrees with the files on disk, tracked and untracked, and the
/// commit holds that tree. Any difference refuses.
fn verify(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Outcome<()> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_verify");
    let unverified = |what: String| Refusal::new("snapshot_unverified", what);
    let written = ctx.text(&["write-tree"], Some(&snapshot.index))?;
    let committed = ctx.text(
        &["rev-parse", &format!("{}^{{tree}}", snapshot.commit)],
        None,
    )?;
    if written != snapshot.tree || committed != snapshot.tree {
        return Err(unverified(format!(
            "the snapshot commit holds tree {committed}, not the working tree {written}"
        )));
    }
    // Refresh the private index's stat data (a modified file stays reported),
    // then compare it with the files on disk.
    ctx.call(
        &["update-index", "-q", "--refresh"],
        Some(&snapshot.index),
        None,
        true,
        &[],
    )?;
    let differing = ctx.bytes(
        &[
            "diff-files",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
        ],
        Some(&snapshot.index),
        None,
        true,
    )?;
    let differing = nul_paths(&differing);
    if !differing.is_empty() {
        return Err(unverified(format!(
            "{} tracked path(s) differ from the snapshot: {}",
            differing.len(),
            differing
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let others = ctx.bytes(
        &["ls-files", "--others", "--exclude-standard", "-z"],
        Some(&snapshot.index),
        None,
        true,
    )?;
    let unsaved: Vec<String> = nul_paths(&others)
        .into_iter()
        .filter(|path| !is_runtime_untracked(path))
        .collect();
    if !unsaved.is_empty() {
        return Err(unverified(format!(
            "{} untracked path(s) are not in the snapshot: {}",
            unsaved.len(),
            unsaved
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}

fn nul_paths(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

/// Write `<common>/aethyme-rescue/<name>.bundle` holding the rescue branch
/// (the commits `upstream` lacks) and prove it with `git bundle verify`.
fn write_bundle(ctx: &Ctx<'_>, inspection: &Inspection, reference: &str) -> Outcome<PathBuf> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_bundle");
    let directory = ctx.common.join(RESCUE_DIR);
    std::fs::create_dir_all(&directory)?;
    let file = directory.join(format!("{}.bundle", inspection.name.replace('/', "-")));
    if file.exists() {
        return Err(Refusal::new(
            "io_failed",
            format!("{} exists already", file.display()),
        ));
    }
    let partial = directory.join(format!(
        "{}.bundle.partial",
        inspection.name.replace('/', "-")
    ));
    std::fs::remove_file(&partial).ok();
    let partial_text = partial.to_string_lossy().into_owned();
    let exclude = format!("^{}", inspection.upstream_commit);
    let built = ctx
        .bytes(
            &["bundle", "create", "-q", &partial_text, reference, &exclude],
            None,
            None,
            false,
        )
        .and_then(|_| {
            ctx.bytes(
                &["bundle", "verify", "-q", &partial_text],
                None,
                None,
                false,
            )
        });
    if let Err(refusal) = built {
        std::fs::remove_file(&partial).ok();
        return Err(Refusal::new(
            "bundle_failed",
            format!(
                "the rescue bundle could not be written and verified: {}",
                refusal.message
            ),
        ));
    }
    std::fs::rename(&partial, &file)?;
    Ok(file)
}

fn create_branch(ctx: &Ctx<'_>, reference: &str, commit: &str) -> Outcome<()> {
    let transaction = format!("create {reference} {commit}\n");
    ctx.bytes(
        &["update-ref", "--stdin"],
        None,
        Some(transaction.as_bytes()),
        false,
    )?;
    Ok(())
}

/// Take back what a refused rescue created: the branch and the bundle. The
/// checkout was never changed, so nothing else needs undoing.
fn withdraw(ctx: &Ctx<'_>, reference: &str, commit: &str, bundle: Option<&Path>) {
    ctx.call(
        &["update-ref", "-d", reference, commit],
        None,
        None,
        false,
        &[],
    )
    .ok();
    if let Some(bundle) = bundle {
        std::fs::remove_file(bundle).ok();
    }
}

fn apply(
    checkout: &GitRepo,
    ctx: &Ctx<'_>,
    main_root: &Path,
    inspection: &Inspection,
    mut report: RescueReport,
    hook: &mut dyn FnMut(Stage),
) -> RescueReport {
    let reference = format!("refs/heads/{}", inspection.name);
    // Everything before the reset changes nothing but the new branch and
    // bundle; a refusal takes both back and drops the marker.
    let snapshot = match snapshot(ctx, inspection) {
        Ok(snapshot) => snapshot,
        Err(refusal) => {
            clear_marker(main_root);
            return finish(report.refused(refusal));
        }
    };
    report.rescue.snapshot_commit = Some(snapshot.commit.clone());
    report.rescue.snapshot_tree = Some(snapshot.tree.clone());
    if let Err(refusal) = create_branch(ctx, &reference, &snapshot.commit) {
        clear_marker(main_root);
        return finish(report.refused(refusal));
    }
    hook(Stage::AfterSnapshot);
    let refuse_before_reset = |report: RescueReport, refusal: Refusal, bundle: Option<&Path>| {
        withdraw(ctx, &reference, &snapshot.commit, bundle);
        clear_marker(main_root);
        let mut report = report.refused(refusal);
        report.rescue = Rescued::default();
        report
    };
    if let Err(refusal) = verify(ctx, &snapshot) {
        return finish(refuse_before_reset(report, refusal, None));
    }
    let bundle = match write_bundle(ctx, inspection, &reference) {
        Ok(bundle) => bundle,
        Err(refusal) => return finish(refuse_before_reset(report, refusal, None)),
    };
    hook(Stage::AfterBundle);
    // One last look, immediately before the move: nothing may have changed
    // since the verification.
    let still = checkout.head_commit().ok().as_deref() == Some(inspection.head.as_str())
        && checkout.current_branch().ok().as_deref() == Some(inspection.branch.as_str());
    if !still {
        return finish(refuse_before_reset(
            report,
            Refusal::new("changed_during_preflight", "HEAD moved after the snapshot"),
            Some(&bundle),
        ));
    }
    if let Err(refusal) = verify(ctx, &snapshot) {
        return finish(refuse_before_reset(report, refusal, Some(&bundle)));
    }
    report.rescue.bundle = Some(bundle.to_string_lossy().into_owned());
    report.recovery = recovery_commands(main_root, inspection, &bundle);
    hook(Stage::BeforeReset);

    let reset = {
        let _span = crate::phase_telemetry::span("main_checkout_rescue_reset");
        checkout.reset_hard_for_rescue(&inspection.upstream_commit, MOVE_BUDGET)
    };
    if let Err(error) = reset {
        // Prove the checkout untouched before dropping the marker.
        let unmoved = checkout.head_commit().ok().as_deref() == Some(inspection.head.as_str())
            && verify(ctx, &snapshot).is_ok();
        if unmoved {
            clear_marker(main_root);
            report.notes.push(format!(
                "the checkout was not changed; the rescue branch {} and its bundle were kept",
                inspection.name
            ));
            return finish(report.refused(Refusal::new("git_refused", first_line(&error))));
        }
        report.outcome = "interrupted";
        report.refusal = Some(Refusal::new(
            "interrupted",
            format!(
                "the reset failed part way ({}); every local change is saved on {}, and the move marker was left for inspection",
                first_line(&error),
                inspection.name
            ),
        ));
        return finish(report);
    }
    if checkout.head_commit().ok().as_deref() != Some(inspection.upstream_commit.as_str()) {
        report.outcome = "interrupted";
        report.refusal = Some(Refusal::new(
            "interrupted",
            "the reset finished but HEAD is not at the upstream; the move marker was left for inspection",
        ));
        return finish(report);
    }
    clear_marker(main_root);
    report.moved_to = Some(inspection.upstream_commit.clone());

    let (removed, kept) = remove_saved_untracked(ctx, inspection, &snapshot);
    report.removed_untracked = removed;
    report.kept_untracked = Listed::of(&kept);
    record_outcome(main_root, inspection);
    report.outcome = "rescued";
    report.notes.push(
        "nothing was pushed; ignored files and the broker's own state under .aethyme/ were not touched"
            .into(),
    );
    finish(report)
}

/// After the reset, remove each saved untracked file whose exact path and
/// content the snapshot holds (the batched `git cat-file -e <snap>:<path>`
/// plus a content comparison). Anything else stays. Returns the number
/// removed and the paths kept.
fn remove_saved_untracked(
    ctx: &Ctx<'_>,
    inspection: &Inspection,
    snapshot: &Snapshot,
) -> (u64, Vec<String>) {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_clean");
    let mut kept: Vec<String> = Vec::new();
    // Paths the reset made tracked (the upstream added them) are not
    // untracked any more.
    let tracked_now: HashSet<String> = ctx
        .bytes(&["ls-files", "-z"], None, None, false)
        .map(|bytes| nul_paths(&bytes).into_iter().collect())
        .unwrap_or_default();
    let mut candidates: Vec<&String> = Vec::new();
    for path in &inspection.saved_untracked {
        if tracked_now.contains(path) {
            continue;
        }
        let plain_file = !path.contains('\n')
            && std::fs::symlink_metadata(ctx.folder.join(path)).is_ok_and(|m| m.is_file());
        if plain_file {
            candidates.push(path);
        } else if std::fs::symlink_metadata(ctx.folder.join(path)).is_ok() {
            kept.push(path.clone());
        }
    }
    if candidates.is_empty() {
        return (0, kept);
    }
    let specs: String = candidates
        .iter()
        .map(|path| format!("{}:{path}\n", snapshot.commit))
        .collect();
    let in_snapshot = ctx
        .bytes(
            &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
            None,
            Some(specs.as_bytes()),
            false,
        )
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let listing: String = candidates.iter().map(|path| format!("{path}\n")).collect();
    let on_disk = ctx
        .bytes(
            &["hash-object", "--stdin-paths"],
            None,
            Some(listing.as_bytes()),
            true,
        )
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let (Ok(in_snapshot), Ok(on_disk)) = (in_snapshot, on_disk) else {
        kept.extend(candidates.iter().map(|path| (*path).clone()));
        return (0, kept);
    };
    let (snapshot_lines, disk_lines): (Vec<&str>, Vec<&str>) =
        (in_snapshot.lines().collect(), on_disk.lines().collect());
    if snapshot_lines.len() != candidates.len() || disk_lines.len() != candidates.len() {
        kept.extend(candidates.iter().map(|path| (*path).clone()));
        return (0, kept);
    }
    let mut removed = 0_u64;
    for (index, path) in candidates.iter().enumerate() {
        let held = snapshot_lines[index]
            .strip_suffix(" blob")
            .is_some_and(|oid| oid == disk_lines[index]);
        if held && std::fs::remove_file(ctx.folder.join(path)).is_ok() {
            removed += 1;
            // Directories the removal emptied; `remove_dir` refuses any that
            // still hold something.
            let mut directory = ctx.folder.join(path);
            while directory.pop() && directory != ctx.folder {
                if std::fs::remove_dir(&directory).is_err() {
                    break;
                }
            }
        } else {
            kept.push((*path).clone());
        }
    }
    (removed, kept)
}

/// Record the outcome in the main-checkout sync state, so `status` reads the
/// checkout as current.
fn record_outcome(main_root: &Path, inspection: &Inspection) {
    let database_exists = crate::broker_db_path(main_root).is_ok_and(|db| db.exists());
    if !database_exists {
        return;
    }
    let Ok(store) = crate::BrokerStore::open_in_repo(main_root) else {
        return;
    };
    let attempt = Attempt {
        outcome: SyncOutcome::Advanced {
            from: inspection.head.clone(),
            to: inspection.upstream_commit.clone(),
            commits: inspection.behind,
            remaining: None,
        },
        observed: Observed {
            branch: Some(inspection.branch.clone()),
            upstream_ref: Some(inspection.upstream_ref.clone()),
            head: Some(inspection.upstream_commit.clone()),
            upstream_head: Some(inspection.upstream_commit.clone()),
            behind: Some(0),
            ahead: Some(0),
            local_changes: Some(0),
            broker_paths_ignored: None,
            blocking_session_id: None,
        },
        overlap_check: None,
        fast_forward: None,
    };
    let state = apply_attempt(
        load_state(&store).unwrap_or_default(),
        &attempt,
        "broker.main-checkout.rescue",
        crate::clock::epoch_ms(),
    );
    save_state(&store, &state);
}

/// How to get anything back, and the push command the rescue never runs.
fn recovery_commands(main_root: &Path, inspection: &Inspection, bundle: &Path) -> Vec<String> {
    let root = crate::broker::shell_quote(&main_root.to_string_lossy());
    let rescue = crate::broker::shell_quote(&inspection.name);
    let head = &inspection.head;
    let mut commands = vec![
        format!("git -C {root} checkout {rescue} -- <path>   # restore one saved file"),
        format!(
            "git -C {root} diff --binary {head} {rescue} | git -C {root} apply --3way   # restore every saved file change onto the current checkout"
        ),
    ];
    if inspection.ahead > 0 {
        commands.push(format!(
            "git -C {root} cherry-pick {}..{head}   # replay the saved local commits",
            inspection.upstream_commit
        ));
    }
    commands.push(format!(
        "git -C {root} log --stat {}..{rescue}   # see everything the rescue holds",
        inspection.upstream_commit
    ));
    commands.push(format!(
        "git -C <other clone> fetch {} '{}:{}'   # bundle copy; the clone needs {}",
        crate::broker::shell_quote(&bundle.to_string_lossy()),
        inspection.name,
        inspection.name,
        inspection.upstream_commit
    ));
    commands.push(format!(
        "git -C {root} push origin {rescue}   # not run: publish the rescue branch yourself if you want a remote copy"
    ));
    commands
}

/// The human form of a report.
pub(crate) fn render_text(report: &RescueReport) -> String {
    // Appends one formatted line. Writing into a String cannot fail, so this
    // keeps the render free of discarded `fmt::Result`s.
    macro_rules! emit {
        ($t:ident, $($arg:tt)*) => {{
            $t.push_str(&format!($($arg)*));
            $t.push('\n');
        }};
    }
    let mut text = String::new();
    let verb = match report.outcome {
        "planned" => "Plan (nothing was changed; add --apply to execute)",
        "rescued" => "Rescued",
        "interrupted" => "Interrupted",
        _ => "Refused",
    };
    emit!(text, "main-checkout rescue: {verb}");
    emit!(text, "  checkout: {}", report.checkout);
    if let (Some(branch), Some(upstream)) = (&report.branch, &report.upstream_ref) {
        emit!(
            text,
            "  {branch} is {} behind and {} ahead of {upstream}",
            report.behind.unwrap_or(0),
            report.ahead.unwrap_or(0)
        );
    }
    if let Some(refusal) = &report.refusal {
        emit!(text, "  refused ({}): {}", refusal.reason, refusal.message);
    }
    let sections = [
        ("local commits", &report.saves.local_commits),
        ("staged", &report.saves.staged),
        ("unstaged", &report.saves.unstaged),
        ("untracked", &report.saves.untracked),
    ];
    if report.head.is_some() {
        emit!(
            text,
            "  {}:",
            if report.mode == "plan" {
                "would save"
            } else {
                "saved"
            }
        );
        for (label, listed) in sections {
            emit!(text, "    {label}: {}", listed.count);
            for path in &listed.paths {
                emit!(text, "      {path}");
            }
            if listed.omitted > 0 {
                emit!(text, "      ... and {} more", listed.omitted);
            }
        }
        if report.runtime_state_untouched > 0 {
            emit!(
                text,
                "    untouched: {} untracked entr{} under .aethyme/",
                report.runtime_state_untouched,
                if report.runtime_state_untouched == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
        if let (Some(from), Some(to)) = (&report.head, &report.upstream_head) {
            emit!(
                text,
                "  {} to {to} (from {from})",
                if report.moved_to.is_some() {
                    "moved"
                } else {
                    "would move"
                }
            );
        }
    }
    if let Some(reference) = &report.rescue.reference {
        emit!(text, "  rescue ref: {reference}");
    }
    if let Some(bundle) = &report.rescue.bundle {
        emit!(text, "  bundle: {bundle}");
    }
    if report.outcome == "rescued" {
        emit!(
            text,
            "  removed {} untracked file(s) the snapshot holds exactly; kept {}",
            report.removed_untracked,
            report.kept_untracked.count
        );
        for path in &report.kept_untracked.paths {
            emit!(text, "    kept: {path}");
        }
    }
    for note in &report.notes {
        emit!(text, "  note: {note}");
    }
    if !report.recovery.is_empty() {
        emit!(text, "  to get anything back:");
        for command in &report.recovery {
            emit!(text, "    {command}");
        }
    }
    text
}

#[cfg(test)]
mod tests;

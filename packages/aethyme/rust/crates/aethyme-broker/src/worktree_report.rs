//! What every worktree on this host is holding, and whether anything would be
//! lost by removing it.
//!
//! Reclamation answers "what may I delete". This answers the question no
//! reclamation can: which checkouts hold work that exists nowhere else, so the
//! per-branch decision -- push it or discard it -- reaches a person. Those
//! checkouts are the majority of the disk a busy fleet accumulates, and no
//! policy can free them, because only their author knows whether the work still
//! matters.
//!
//! Strictly read-only. It walks, it reads git state, it prints.

use crate::git::{GitRepo, GitWorktreeInfo};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod assembly;
mod inspection;
mod parallel;
mod paths;
mod prunable;
mod registration;
mod work_state;

pub use assembly::build;
pub use assembly::build_with;
pub(crate) use assembly::build_with_deadline;
use inspection::inspect_checkout;
use inspection::not_inspected_checkout;
use inspection::size_checkout;
pub(crate) use parallel::inspect_in_parallel;
use parallel::inspect_in_parallel_until;
use paths::same_path;
use paths::tree_usage;
pub(crate) use prunable::append_prunable_registrations_until;
use prunable::append_prunable_rows_until;
use prunable::sort_report;
use registration::git_state;
use registration::identify_registration;
use registration::short_branch;

/// Whether removing a worktree would lose anything.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WorkState {
    /// Changes that are not in any commit.
    Uncommitted { files: usize },
    /// Commits that no remote branch contains.
    Unpushed { commits: usize },
    /// Clean, and every commit is reachable from a remote.
    Recoverable,
    /// Present on disk but not a git checkout; nothing can be said about it.
    NotACheckout,
    /// Git retains a registration marked prunable; its work could not be classified.
    PrunableRegistration,
    /// The report budget ended before Git could determine whether this
    /// checkout contains unique work. Treat it as unique until inspected.
    NotInspected,
}

/// Git registration details for a checkout matched to Git's inventory.
/// None means the checkout's registration state could not be confirmed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GitWorktreeState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub detached: bool,
    pub locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
    pub prunable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prunable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeRow {
    /// The repository root this worktree belongs to, as the host names it.
    pub repository: String,
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub bytes: u64,
    /// Unique filesystem nodes below this checkout, including its root.
    pub inodes: u64,
    /// Where `bytes` and `inodes` came from. `unmeasured` means both are 0
    /// because the report's sizing budget ran out first (#559).
    pub size: SizeSource,
    /// When a `recorded` size was measured, in Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_measured_at_ms: Option<i64>,
    /// Days since the last commit. Absent when there is no commit to date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_days: Option<i64>,
    #[serde(flatten)]
    pub work: WorkState,
    /// A session is using this checkout right now.
    pub live: bool,
    /// Git's lock and prune state, when the registration was readable.
    pub git: Option<GitWorktreeState>,
    /// Whether Git listed this checkout. Absent when this is not a checkout or
    /// the inventory could not be read; see git_error for the latter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_registered: Option<bool>,
    /// Why Git inventory could not be read. A missing registration is reported
    /// separately by git_registered = false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeReport {
    pub rows: Vec<WorktreeRow>,
    /// A floor when `unmeasured_count` is non-zero.
    pub total_bytes: u64,
    pub total_inodes: u64,
    /// Bytes held by checkouts whose work exists nowhere else; a floor when
    /// `unmeasured_count` is non-zero.
    pub unique_work_bytes: u64,
    pub unique_work_inodes: u64,
    pub unique_work_count: usize,
    /// `bounded` (the default: recorded sizes, then walks within
    /// [`WORKTREE_REPORT_SIZE_BUDGET`]) or `measure` (every checkout walked).
    pub size_scan: &'static str,
    /// Rows whose size was not measured within the budget.
    pub unmeasured_count: usize,
    /// Checks skipped when the interactive report deadline expired. A partial
    /// row is never a clean or recoverable verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
}

type InventoryCache = BTreeMap<PathBuf, Result<Vec<GitWorktreeInfo>, String>>;

/// End-to-end work budget for a default `worktrees` report.
///
/// Git inspection, registration inventory and sizing share this deadline; a
/// host holding hundreds of checkouts must return partial, conservative rows
/// instead of waiting for each repository in turn (#460). `--measure` still
/// walks every checkout, as before.
pub const WORKTREE_REPORT_SIZE_BUDGET: std::time::Duration = std::time::Duration::from_secs(7);

/// Upper bound on the threads inspecting checkouts at once. The work is
/// process spawns and filesystem reads, not CPU.
const INSPECTION_WORKERS: usize = 8;

/// How a report sizes the checkouts it lists.
#[derive(Debug, Clone, Copy)]
pub enum WorktreeSizing {
    /// Walk every checkout to completion.
    Measure,
    /// Use a recorded measurement where one exists, and walk the rest for at
    /// at most `budget` from the start of the report. A checkout the walk or
    /// Git inspection did not finish is reported as unmeasured or unknown
    /// rather than as a partial, clean or recoverable result.
    Bounded { budget: std::time::Duration },
}

/// Where a row's `bytes` and `inodes` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeSource {
    /// Walked by this report.
    Measured,
    /// Taken from the repository's size records; see `size_measured_at_ms`.
    Recorded,
    /// Not walked within the report's budget. `bytes` and `inodes` are 0 and
    /// mean nothing; the report's totals are floors.
    Unmeasured,
}

struct Sized {
    usage: crate::disk_headroom::DirectoryUsage,
    source: SizeSource,
    measured_at_ms: Option<i64>,
}

/// What one checkout holds, read without changing it. Registration is matched
/// afterwards, once per repository, so this needs no shared state and can run
/// on a worker thread.
struct CheckoutState {
    /// The main checkout of the repository this worktree belongs to, and this
    /// checkout's own top level; `None` when the path is not a checkout.
    roots: Option<(PathBuf, PathBuf)>,
    branch: Option<String>,
    idle_days: Option<i64>,
    work: WorkState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_workers_run_git_under_the_callers_isolation() {
        let items = [0_u8; 4];
        let plain = crate::git::current_git_isolation();
        assert!(
            inspect_in_parallel(&items, |_| crate::git::current_git_isolation())
                .iter()
                .all(|seen| *seen == plain)
        );

        let _isolated = crate::git::graph_verification_git_guard();
        let isolated = crate::git::current_git_isolation();
        assert_ne!(isolated, plain);
        assert!(
            inspect_in_parallel(&items, |_| crate::git::current_git_isolation())
                .iter()
                .all(|seen| *seen == isolated),
            "a worker without the flag reads the inherited Git environment"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        assert!(
            inspect_in_parallel_until(&items, deadline, |_| crate::git::current_git_isolation())
                .iter()
                .all(|seen| *seen == Some(isolated))
        );
    }

    fn run_git(path: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn checkout(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.email", "t@t"],
            vec!["config", "user.name", "t"],
        ] {
            run_git(&path, &args);
        }
        std::fs::write(path.join("file.txt"), "one\n").unwrap();
        for args in [vec!["add", "-A"], vec!["commit", "-qm", "one"]] {
            run_git(&path, &args);
        }
        path
    }

    #[test]
    fn inventory_failure_is_distinct_from_an_unregistered_checkout() {
        let path = Path::new("/repo/checkout");
        let (state, registered, error) =
            identify_registration(path, Err("git worktree list timed out"));
        assert_eq!(state, None);
        assert_eq!(registered, None);
        assert_eq!(error.as_deref(), Some("git worktree list timed out"));

        let (state, registered, error) = identify_registration(path, Ok(&[] as &[GitWorktreeInfo]));
        assert_eq!(state, None);
        assert_eq!(registered, Some(false));
        assert_eq!(error, None);
    }

    #[test]
    fn report_matches_detached_and_locked_worktree_inventory() {
        let tmp = tempfile::tempdir().unwrap();
        let main = checkout(tmp.path(), "main");
        let linked = tmp.path().join("linked");
        let linked_arg = linked.to_str().unwrap();
        run_git(&main, &["worktree", "add", "--detach", linked_arg]);
        run_git(
            &main,
            &[
                "worktree",
                "lock",
                "--reason",
                "keep for review",
                linked_arg,
            ],
        );

        let report = build(
            &[
                ("repo".to_string(), main),
                ("repo".to_string(), linked.clone()),
            ],
            &BTreeSet::new(),
        );
        let row = report
            .rows
            .iter()
            .find(|row| same_path(&row.path, &linked))
            .unwrap();
        assert_eq!(row.git_registered, Some(true));
        let git = row.git.as_ref().unwrap();
        assert!(git.detached);
        assert!(git.locked);
        assert_eq!(git.lock_reason.as_deref(), Some("keep for review"));
    }

    #[test]
    fn report_includes_missing_prunable_registrations() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let main = checkout(&root, "main");
        let missing = root.join("removed");
        let missing_arg = missing.to_str().unwrap();
        run_git(&main, &["worktree", "add", "--detach", missing_arg]);
        std::fs::remove_dir_all(&missing).unwrap();

        let inventory = GitRepo::discover(&main)
            .unwrap()
            .worktree_inventory()
            .unwrap();
        assert!(
            inventory
                .iter()
                .any(|entry| same_path(&entry.path, &missing) && entry.prunable),
            "fixture should produce a prunable registration: {inventory:?}"
        );

        let report = build(&[("repo".to_string(), main)], &BTreeSet::new());
        let row = report
            .rows
            .iter()
            .find(|row| same_path(&row.path, &missing))
            .unwrap();
        assert_eq!(row.work, WorkState::PrunableRegistration);
        assert_eq!(row.bytes, 0);
        assert_eq!(row.inodes, 0);
        assert_eq!(row.git_registered, Some(true));
        assert!(row.git.as_ref().unwrap().prunable);
    }

    /// A checkout with no remote holds its commits and nothing else does.
    #[test]
    fn a_commit_no_remote_holds_is_reported_as_unique_work() {
        let tmp = tempfile::tempdir().unwrap();
        let path = checkout(tmp.path(), "solo");
        let report = build(&[("repo".to_string(), path.clone())], &BTreeSet::new());
        assert_eq!(report.rows.len(), 1);
        assert!(
            matches!(report.rows[0].work, WorkState::Unpushed { commits } if commits >= 1),
            "{:?}",
            report.rows[0]
        );
        assert_eq!(report.unique_work_count, 1);
        assert!(report.unique_work_bytes > 0);
        assert!(report.rows[0].inodes > 0);
        assert_eq!(report.total_inodes, report.rows[0].inodes);
        assert_eq!(report.unique_work_inodes, report.rows[0].inodes);
    }

    /// Untracked build output is not work. Counting it would mark every
    /// checkout that has ever been built as holding something unique, which is
    /// the noise that makes a report like this ignorable.
    #[test]
    fn untracked_build_output_is_not_uncommitted_work() {
        let tmp = tempfile::tempdir().unwrap();
        let path = checkout(tmp.path(), "built");
        std::fs::create_dir_all(path.join("target/debug")).unwrap();
        std::fs::write(path.join("target/debug/binary"), "x".repeat(2048)).unwrap();
        std::fs::create_dir_all(path.join("node_modules/pkg")).unwrap();
        std::fs::write(path.join("node_modules/pkg/index.js"), "x\n").unwrap();

        let report = build(&[("repo".to_string(), path)], &BTreeSet::new());
        assert!(
            !matches!(report.rows[0].work, WorkState::Uncommitted { .. }),
            "build output must not read as uncommitted work: {:?}",
            report.rows[0]
        );
    }

    /// A real edit is work, and outranks the unpushed commits underneath it.
    #[test]
    fn an_edited_file_is_reported_before_anything_recoverable() {
        let tmp = tempfile::tempdir().unwrap();
        let dirty = checkout(tmp.path(), "dirty");
        std::fs::write(dirty.join("file.txt"), "edited\n").unwrap();
        let quiet = checkout(tmp.path(), "quiet");

        let report = build(
            &[
                ("repo".to_string(), quiet),
                ("repo".to_string(), dirty.clone()),
            ],
            &BTreeSet::new(),
        );
        assert_eq!(report.rows.len(), 2);
        assert!(
            matches!(report.rows[0].work, WorkState::Uncommitted { files } if files >= 1),
            "work at risk sorts first: {:?}",
            report.rows
        );
        assert_eq!(report.rows[0].path, dirty);
    }

    #[test]
    fn a_live_checkout_is_marked_so_busy_reads_differently_from_abandoned() {
        let tmp = tempfile::tempdir().unwrap();
        let path = checkout(tmp.path(), "busy");
        let live: BTreeSet<PathBuf> = [path.clone()].into_iter().collect();
        let report = build(&[("repo".to_string(), path)], &live);
        assert!(report.rows[0].live);
    }

    #[test]
    fn a_directory_that_is_not_a_checkout_says_so_rather_than_being_counted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plain");
        std::fs::create_dir_all(&path).unwrap();
        let report = build(&[("repo".to_string(), path)], &BTreeSet::new());
        assert_eq!(report.rows[0].work, WorkState::NotACheckout);
        assert_eq!(
            report.unique_work_count, 0,
            "nothing can be said about it, so it is not counted as work at risk"
        );
    }

    /// #460: a report with no remaining budget names the checks it skipped
    /// instead of claiming an empty host or classifying unseen work as clean.
    #[test]
    fn an_expired_report_budget_names_uninspected_worktrees() {
        let tmp = tempfile::tempdir().unwrap();
        let clean = checkout(tmp.path(), "clean");
        let dirty = checkout(tmp.path(), "dirty");
        std::fs::write(dirty.join("file.txt"), "edited\n").unwrap();
        let report = build_with(
            &[("repo".to_string(), clean), ("repo".to_string(), dirty)],
            &BTreeSet::new(),
            WorktreeSizing::Bounded {
                budget: std::time::Duration::ZERO,
            },
        );

        assert_eq!(report.size_scan, "bounded");
        // Neither checkout was reached, so both are listed as not inspected
        // and counted as holding unique work; an empty report would read as
        // "nothing at risk here".
        assert_eq!(report.rows.len(), 2, "{report:?}");
        for row in &report.rows {
            assert_eq!(row.work, WorkState::NotInspected, "{row:?}");
            assert_eq!(row.size, SizeSource::Unmeasured, "{row:?}");
        }
        assert_eq!(report.unique_work_count, 2);
        for check in ["worktree_discovery", "worktree_inspection"] {
            assert!(
                report.deferred_checks.contains(&check.to_string()),
                "{check}: {:?}",
                report.deferred_checks
            );
        }
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["unique_work_count"], 2);
        assert_eq!(json["rows"][0]["state"], "not_inspected");
    }

    /// A recorded measurement answers without a walk, so a host whose
    /// checkouts were sized by `gc plan` or status warming lists instantly,
    /// and the row says how old the figure is.
    #[test]
    fn a_recorded_size_is_used_without_walking_and_says_when_it_was_measured() {
        let tmp = tempfile::tempdir().unwrap();
        let path = checkout(tmp.path(), "recorded");
        std::fs::write(path.join(".git/info/exclude"), ".aethyme/\n").unwrap();
        let mut records = crate::measurement::SizeRecords::default();
        records.record_usage(&path.to_string_lossy(), 4_242, Some(7), 1_700_000_000_000);
        std::fs::create_dir_all(path.join(".aethyme")).unwrap();
        std::fs::write(
            path.join(".aethyme/worktree-sizes.json"),
            serde_json::to_vec(&records).unwrap(),
        )
        .unwrap();

        let report = build_with(
            &[("repo".to_string(), path)],
            &BTreeSet::new(),
            WorktreeSizing::Bounded {
                budget: std::time::Duration::from_secs(10),
            },
        );
        let row = &report.rows[0];
        assert_eq!(row.size, SizeSource::Recorded);
        assert_eq!((row.bytes, row.inodes), (4_242, 7));
        assert_eq!(row.size_measured_at_ms, Some(1_700_000_000_000));
        assert_eq!(report.unmeasured_count, 0);
        assert_eq!(row.work, WorkState::Unpushed { commits: 1 });
    }

    #[test]
    fn measuring_walks_every_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let path = checkout(tmp.path(), "measured");
        let report = build(&[("repo".to_string(), path)], &BTreeSet::new());
        assert_eq!(report.size_scan, "measure");
        assert_eq!(report.rows[0].size, SizeSource::Measured);
        assert!(report.rows[0].bytes > 0);
        assert_eq!(report.unmeasured_count, 0);
    }

    #[test]
    fn parallel_inspection_keeps_input_order() {
        let items: Vec<usize> = (0..200).collect();
        let doubled = inspect_in_parallel(&items, |item| item * 2);
        assert_eq!(
            doubled,
            items.iter().map(|item| item * 2).collect::<Vec<_>>()
        );
        assert!(inspect_in_parallel(&Vec::<usize>::new(), |item| *item).is_empty());
    }
}

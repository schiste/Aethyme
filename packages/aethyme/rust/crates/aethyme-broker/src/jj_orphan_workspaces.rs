//! Forget JJ workspaces whose working copy no longer exists.
//!
//! The broker gives every spawned session checkout of a colocated JJ
//! repository its own workspace (`jj workspace add`, see [`crate::vcs`]) and
//! forgets it when it removes the checkout. Checkouts removed by a path that
//! skipped the forget, or whose forget failed, leave the workspace named in
//! the head view: on the busiest repository 775 of 1,006 workspaces pointed
//! at directories that no longer existed, and the JJ operation-history trim
//! refuses to run while any does.
//!
//! The detached worker runs this lane after the rerere lane. A workspace is
//! forgotten only when every guard holds ([`judge`]): it is not `default`,
//! JJ recorded an absolute path for it, that path's volume is mounted, the
//! working copy (`<path>/.jj/working_copy`) does not exist, and no open
//! session whose checkout is neither parked nor retired records that path as
//! its checkout (a closed session's checkout is only ever removed, and a
//! parked or retired one comes back as a plain Git worktree without `.jj`,
//! so none gets its old workspace back). The directory itself may exist: a
//! checkout path a later session reused as a plain Git worktree keeps the
//! old workspace's name in the view with no working copy behind it, and the
//! operation-history trim stops on it exactly as on a removed directory
//! (seen on the busiest repository, 2026-12-15). A workspace on an
//! unmounted volume skips the whole pass. Every guard is judged again under
//! the JJ workspace lock (the lock `jj workspace add` holds) immediately
//! before each `jj workspace forget`, which names up to [`BATCH`]
//! workspaces; a pass forgets at most the configured cap.
//!
//! `[cleanup] forget_orphan_jj_workspaces` (default `true`, a cap of
//! [`DEFAULT_PER_PASS`]): `false` or `0` turns the lane off, a positive
//! integer sets the per-pass cap.
//!
//! JJ 0.47 keeps a second record, `.jj/repo/workspace_store/index` (name to
//! path), that `jj workspace forget` leaves in place and `jj workspace
//! remove` refuses to touch once the directory is gone or the name is no
//! longer in the view. No JJ command drops such an entry, so this lane
//! leaves the index alone; JJ reads it only to resolve a named workspace's
//! root.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

mod forget_orphans;
mod judgement;
mod lane;
mod listing;
mod pass_due;
mod planning;
mod settings;
#[cfg(test)]
mod tests;

pub(crate) use forget_orphans::forget_orphans;
pub(crate) use judgement::judge;
pub(crate) use judgement::volume_root;
pub(crate) use judgement::volume_root_mounted;
pub(crate) use listing::list_workspaces;
use listing::normalized;
#[cfg(test)]
pub(crate) use listing::parse_listing;
pub(crate) use pass_due::due_marker;
pub(crate) use pass_due::request_pass_soon;
pub(crate) use planning::plan;
pub(crate) use settings::configured_per_pass;
pub(crate) use settings::parse_per_pass;

/// `[cleanup]` key: the lane's switch and per-pass cap.
pub(crate) const CONFIG_KEY: &str = "forget_orphan_jj_workspaces";

/// Workspaces one pass forgets at most when the key is `true` or absent.
pub(crate) const DEFAULT_PER_PASS: usize = 200;

/// Largest per-pass cap the key accepts.
const MAX_PER_PASS: i64 = 10_000;

/// Workspace names one `jj workspace forget` names at most.
pub(crate) const BATCH: usize = 25;

/// Broker meta key: the earliest epoch-ms the lane runs again.
const DUE_KEY: &str = "jj_orphan_workspaces.next_due_ms";

/// Broker meta key: the last pass's report ([`JjOrphanWorkspaceReport`]).
pub(crate) const SUMMARY_KEY: &str = "jj_orphan_workspaces.summary";

/// Re-run gap after a pass that forgot workspaces or stopped early.
const BUSY_INTERVAL_MS: i64 = 15 * 60_000;

/// Re-run gap after a pass that found nothing to forget.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;

/// Re-run gap after a pass that could not decide or failed.
const RETRY_INTERVAL_MS: i64 = 3_600_000;

/// Bound of the workspace listing.
const LIST_LIMIT: Duration = Duration::from_secs(60);

/// Bound of one batched `jj workspace forget`.
const FORGET_BATCH_LIMIT: Duration = Duration::from_secs(120);

/// How long a batch waits for the JJ workspace lock.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// Wall-clock bound of one pass.
const PASS_BUDGET: Duration = Duration::from_secs(180);

/// One line per workspace: its name, a tab, the root JJ recorded.
const LIST_TEMPLATE: &str = r#"name ++ "\t" ++ self.root() ++ "\n""#;

/// One workspace as JJ's head view names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordedWorkspace {
    pub(crate) name: String,
    /// The root JJ recorded; `None` when it printed none.
    pub(crate) root: Option<PathBuf>,
}

/// What the host says about one recorded path.
pub(crate) trait Probe {
    /// The volume holding `path` is mounted.
    fn volume_mounted(&self, path: &Path) -> bool;
    /// JJ's working copy for the workspace rooted at `path`
    /// (`.jj/working_copy`) exists, or its absence cannot be ruled out.
    fn working_copy_present(&self, path: &Path) -> bool;
    /// A session the broker still holds records `path` as its checkout.
    fn owned_by_session(&self, path: &Path) -> bool;
}

/// Why a workspace stays, or that it may be forgotten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Forget,
    Keep(&'static str),
}

/// The real host, with the checkout paths of every open or closed session.
pub(crate) struct HostProbe {
    owned: BTreeSet<PathBuf>,
}

impl Probe for HostProbe {
    fn volume_mounted(&self, path: &Path) -> bool {
        volume_root_mounted(&volume_root(path))
    }

    fn working_copy_present(&self, path: &Path) -> bool {
        match std::fs::symlink_metadata(path.join(".jj").join("working_copy")) {
            Ok(_) => true,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn owned_by_session(&self, path: &Path) -> bool {
        self.owned.contains(path) || self.owned.contains(&normalized(path))
    }
}

/// One workspace a pass would forget.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JjOrphanWorkspace {
    pub name: String,
    pub path: PathBuf,
}

/// What a pass (or a dry run) saw and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JjOrphanWorkspaceReport {
    pub at: i64,
    /// Read-only report: nothing was forgotten.
    pub dry_run: bool,
    /// `[cleanup] forget_orphan_jj_workspaces` resolved: `0` is off.
    pub per_pass: usize,
    /// Workspaces the head view names, `default` included.
    pub examined: usize,
    /// Every workspace the rule judges orphaned now.
    pub orphans: Vec<JjOrphanWorkspace>,
    pub kept_by_reason: BTreeMap<String, u64>,
    /// Names forgotten by this pass (always empty in a dry run).
    pub forgotten: Vec<String>,
    /// `jj workspace forget` calls made.
    pub forget_batches: u64,
    /// Why the pass did not decide, or stopped early.
    pub skipped: Option<String>,
    /// The error that stopped the pass, when one did.
    pub error: Option<String>,
    /// The last failed forget made when a checkout was removed (cleanup,
    /// retirement, parking), as recorded in
    /// [`crate::vcs::LAST_FORGET_FAILURE_FILE`]: a dry run reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_removal_forget_failure: Option<String>,
}

/// What a batch re-reads under the JJ workspace lock: the head view's
/// name-to-root pairs and the checkout paths of open or closed sessions.
pub(crate) struct Fresh {
    pub(crate) listing: BTreeMap<String, Option<PathBuf>>,
    pub(crate) owned: HostProbe,
}

/// Forgets named workspaces while holding the JJ workspace lock.
pub(crate) trait Forgetter {
    /// Take the lock, re-read the [`Fresh`] state, run `decide` on it,
    /// forget the names it returns (one call) and release the lock; the
    /// names forgotten.
    fn forget_locked(
        &mut self,
        decide: &mut dyn FnMut(&Fresh) -> Vec<String>,
    ) -> Result<Vec<String>, String>;
}

/// The real forgetter: under the workspace lock, list the head view and
/// read the sessions again, then `jj --ignore-working-copy workspace forget
/// -- <names>...` in the registrar workspace (the canonical checkout when
/// there is none), bounded in time. Forgetting edits only the view: no working copy is snapshotted and Git's HEAD and
/// refs are not imported.
pub(crate) struct JjForgetter<'a> {
    pub(crate) main_root: &'a Path,
    pub(crate) sessions: &'a dyn Fn() -> Result<Vec<PathBuf>, String>,
}

impl Forgetter for JjForgetter<'_> {
    fn forget_locked(
        &mut self,
        decide: &mut dyn FnMut(&Fresh) -> Vec<String>,
    ) -> Result<Vec<String>, String> {
        let main_root = self.main_root;
        let sessions = self.sessions;
        crate::vcs::with_workspace_lock_within(main_root, LOCK_WAIT, || {
            let fresh = Fresh::new(list_workspaces(main_root)?, sessions()?);
            let names = decide(&fresh);
            if names.is_empty() {
                return Ok(names);
            }
            let _span = crate::phase_telemetry::span("jj_orphan_workspace_forget_batch");
            let mut args = vec!["--ignore-working-copy", "workspace", "forget", "--"];
            args.extend(names.iter().map(String::as_str));
            crate::vcs::run_jj_in_canonical_checkout_within(
                &crate::jj_registrar::directory(main_root),
                &args,
                FORGET_BATCH_LIMIT,
            )
            .map(|_| names)
        })?
    }
}

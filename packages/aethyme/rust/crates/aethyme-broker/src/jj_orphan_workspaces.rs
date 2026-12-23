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

/// The lane's per-pass cap from one `[cleanup]` value: `None` is the
/// default, `false` and `0` are off.
pub(crate) fn parse_per_pass(value: Option<&toml::Value>) -> Result<usize, String> {
    match value {
        None | Some(toml::Value::Boolean(true)) => Ok(DEFAULT_PER_PASS),
        Some(toml::Value::Boolean(false)) => Ok(0),
        Some(toml::Value::Integer(cap)) if (0..=MAX_PER_PASS).contains(cap) => {
            Ok(usize::try_from(*cap).unwrap_or(0))
        }
        Some(_) => Err(format!(
            "[cleanup] {CONFIG_KEY} must be true, false or a whole number from 0 to {MAX_PER_PASS}"
        )),
    }
}

/// The configured per-pass cap; `0` (off) when the configuration cannot be
/// read, as the removal lanes treat an unreadable policy.
pub(crate) fn configured_per_pass(main_root: &Path) -> usize {
    let text = match crate::cleanup_config::cleanup_config_toml(main_root) {
        Ok(None) => return DEFAULT_PER_PASS,
        Ok(Some((_, text))) => text,
        Err(_) => return 0,
    };
    let Ok(root) = toml::from_str::<toml::Value>(&text) else {
        return 0;
    };
    parse_per_pass(
        root.get("cleanup")
            .and_then(|cleanup| cleanup.get(CONFIG_KEY)),
    )
    .unwrap_or(0)
}

/// One workspace as JJ's head view names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordedWorkspace {
    pub(crate) name: String,
    /// The root JJ recorded; `None` when it printed none.
    pub(crate) root: Option<PathBuf>,
}

/// Parse [`LIST_TEMPLATE`] output.
pub(crate) fn parse_listing(text: &str) -> Vec<RecordedWorkspace> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('\t') {
            Some((name, root)) => RecordedWorkspace {
                name: name.to_string(),
                root: (!root.is_empty()).then(|| PathBuf::from(root)),
            },
            None => RecordedWorkspace {
                name: line.to_string(),
                root: None,
            },
        })
        .collect()
}

/// List the workspaces of the head view without snapshotting any working
/// copy or merging divergent operations: a read.
pub(crate) fn list_workspaces(main_root: &Path) -> Result<Vec<RecordedWorkspace>, String> {
    let _span = crate::phase_telemetry::span("jj_orphan_workspace_list");
    crate::vcs::run_jj_in_canonical_checkout_within(
        main_root,
        &[
            "--ignore-working-copy",
            "--at-op",
            "@",
            "workspace",
            "list",
            "-T",
            LIST_TEMPLATE,
        ],
        LIST_LIMIT,
    )
    .map(|text| parse_listing(&text))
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

/// The orphan rule for one workspace, as a pure function of the probe.
pub(crate) fn judge(workspace: &RecordedWorkspace, probe: &impl Probe) -> Verdict {
    if workspace.name == "default" {
        return Verdict::Keep("default");
    }
    let Some(root) = workspace.root.as_deref() else {
        return Verdict::Keep("no_recorded_path");
    };
    if !root.is_absolute() {
        return Verdict::Keep("relative_path");
    }
    if !probe.volume_mounted(root) {
        return Verdict::Keep("volume_unmounted");
    }
    if probe.working_copy_present(root) {
        return Verdict::Keep("present");
    }
    if probe.owned_by_session(root) {
        return Verdict::Keep("owned_by_session");
    }
    Verdict::Forget
}

/// The mount point a path's volume is expected at: `/Volumes/<name>`,
/// `/mnt/<name>`, `/media/<user>/<name>` or `/run/media/<user>/<name>`, and
/// `/` for every other path.
pub(crate) fn volume_root(path: &Path) -> PathBuf {
    let parts: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    let first = parts.first().and_then(|part| part.to_str());
    let second = parts.get(1).and_then(|part| part.to_str());
    let depth = match (first, second) {
        (Some("Volumes" | "mnt"), _) => 2,
        (Some("media"), _) => 3,
        (Some("run"), Some("media")) => 4,
        _ => 0,
    };
    let mut root = PathBuf::from("/");
    if depth > 0 && parts.len() >= depth {
        root.extend(&parts[..depth]);
    }
    root
}

/// A volume root is mounted when it exists on another device than its
/// parent. A leftover mount-point directory is not a mounted volume.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn volume_root_mounted(root: &Path) -> bool {
    let Some(parent) = root.parent() else {
        return true;
    };
    let Ok(here) = std::fs::metadata(root) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::metadata(parent).is_ok_and(|up| up.dev() != here.dev())
    }
    #[cfg(not(unix))]
    {
        here.is_dir()
    }
}

/// The real host, with the checkout paths of every open or closed session.
pub(crate) struct HostProbe {
    owned: BTreeSet<PathBuf>,
}

impl HostProbe {
    pub(crate) fn new(owned_paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut owned = BTreeSet::new();
        for path in owned_paths {
            owned.insert(normalized(&path));
            owned.insert(path);
        }
        Self { owned }
    }
}

/// A path with its parent resolved (symlinks, `/var` against
/// `/private/var`), so a recorded and a listed spelling compare equal.
fn normalized(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map(|parent| parent.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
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

impl JjOrphanWorkspaceReport {
    fn keep(&mut self, reason: &'static str) {
        *self.kept_by_reason.entry(reason.to_string()).or_default() += 1;
    }
}

/// Judge every listed workspace. Any workspace on an unmounted volume
/// skips the pass: nothing is an orphan then.
pub(crate) fn plan(
    workspaces: &[RecordedWorkspace],
    probe: &impl Probe,
    report: &mut JjOrphanWorkspaceReport,
) {
    let _span = crate::phase_telemetry::span("jj_orphan_workspace_judge");
    report.examined = workspaces.len();
    for workspace in workspaces {
        match (judge(workspace, probe), workspace.root.as_ref()) {
            (Verdict::Forget, Some(path)) => report.orphans.push(JjOrphanWorkspace {
                name: workspace.name.clone(),
                path: path.clone(),
            }),
            (Verdict::Forget, None) => report.keep("no_recorded_path"),
            (Verdict::Keep(reason), _) => report.keep(reason),
        }
    }
    if report.kept_by_reason.contains_key("volume_unmounted") {
        report.skipped = Some("volume_unmounted".into());
        report.orphans.clear();
    }
}

/// What a batch re-reads under the JJ workspace lock: the head view's
/// name-to-root pairs and the checkout paths of open or closed sessions.
pub(crate) struct Fresh {
    pub(crate) listing: BTreeMap<String, Option<PathBuf>>,
    pub(crate) owned: HostProbe,
}

impl Fresh {
    pub(crate) fn new(workspaces: Vec<RecordedWorkspace>, owned: Vec<PathBuf>) -> Self {
        Self {
            listing: workspaces
                .into_iter()
                .map(|workspace| (workspace.name, workspace.root))
                .collect(),
            owned: HostProbe::new(owned),
        }
    }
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

/// The verdict on one planned orphan under the lock: its name must still
/// name the judged root, no session may record that root now, and the rule
/// must still hold.
pub(crate) fn judge_again(
    orphan: &JjOrphanWorkspace,
    fresh: &Fresh,
    probe: &impl Probe,
) -> Verdict {
    match fresh.listing.get(&orphan.name) {
        None => return Verdict::Keep("no_longer_listed"),
        Some(root) if root.as_deref() != Some(orphan.path.as_path()) => {
            return Verdict::Keep("changed_since_listing");
        }
        Some(_) => {}
    }
    if fresh.owned.owned_by_session(&orphan.path) {
        return Verdict::Keep("owned_by_session");
    }
    judge(
        &RecordedWorkspace {
            name: orphan.name.clone(),
            root: Some(orphan.path.clone()),
        },
        probe,
    )
}

/// Forget the planned orphans: at most `per_pass`, [`BATCH`] per call,
/// each one judged again under the lock immediately before its forget.
pub(crate) fn forget_orphans(
    probe: &impl Probe,
    forgetter: &mut impl Forgetter,
    per_pass: usize,
    deadline: Instant,
    report: &mut JjOrphanWorkspaceReport,
) {
    let take = report.orphans.len().min(per_pass);
    for _ in take..report.orphans.len() {
        report.keep("pass_cap");
    }
    if take < report.orphans.len() {
        report.skipped = Some("pass_cap".into());
    }
    let planned = report.orphans[..take].to_vec();
    for (index, chunk) in planned.chunks(BATCH).enumerate() {
        if Instant::now() >= deadline {
            for _ in planned[index * BATCH..].iter() {
                report.keep("pass_budget");
            }
            report.skipped = Some("pass_budget".into());
            return;
        }
        let mut changed: Vec<&'static str> = Vec::new();
        let mut decide = |fresh: &Fresh| {
            changed.clear();
            chunk
                .iter()
                .filter_map(|orphan| match judge_again(orphan, fresh, probe) {
                    Verdict::Forget => Some(orphan.name.clone()),
                    Verdict::Keep(reason) => {
                        changed.push(reason);
                        None
                    }
                })
                .collect()
        };
        let result = forgetter.forget_locked(&mut decide);
        for reason in changed {
            report.keep(reason);
        }
        match result {
            Ok(names) => {
                if !names.is_empty() {
                    report.forget_batches += 1;
                }
                report.forgotten.extend(names);
            }
            Err(error) => {
                for _ in planned[index * BATCH..].iter() {
                    report.keep("forget_failed");
                }
                report.skipped = Some("forget_failed".into());
                report.error = Some(error);
                return;
            }
        }
    }
}

/// The marker a failed forget leaves so the next worker run passes at once
/// instead of waiting out the lane's interval.
pub(crate) fn due_marker(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/jj-orphan-workspaces.due")
}

/// Make the lane due on the next worker run (a removal's forget failed).
pub(crate) fn request_pass_soon(main_root: &Path) {
    let marker = due_marker(main_root);
    if let Some(parent) = marker.parent() {
        crate::warn_unrecorded(
            "create the JJ orphan workspace marker directory",
            std::fs::create_dir_all(parent),
        );
    }
    crate::warn_unrecorded(
        "ask the JJ orphan workspace rule to run soon",
        std::fs::write(&marker, b""),
    );
}

impl crate::Broker {
    /// One bounded pass of the orphan rule. Cheap when off or not due: a
    /// config read and one meta read.
    pub(crate) fn run_jj_orphan_workspace_lane(&self) -> Option<JjOrphanWorkspaceReport> {
        let per_pass = configured_per_pass(self.main_root());
        if per_pass == 0 || !self.main_root().join(".jj").is_dir() {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        let marker = due_marker(self.main_root());
        let requested = marker.exists();
        if !due && !requested {
            return None;
        }
        if requested {
            // Consumed before the pass: a forget failing during it asks again.
            crate::warn_unrecorded(
                "consume the JJ orphan workspace pass request",
                std::fs::remove_file(&marker),
            );
            crate::phase_telemetry::add("jj_orphan_workspace_pass_requested", Duration::ZERO);
        }
        let _span = crate::phase_telemetry::span("jj_orphan_workspace_pass");
        // Claim the slot first, so a pass that dies is not retried at once.
        crate::warn_unrecorded(
            "schedule the JJ orphan workspace rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(RETRY_INTERVAL_MS).to_string()),
        );
        let report = self.jj_orphan_workspace_pass(per_pass, false);
        let interval = if report.error.is_some()
            || matches!(
                report.skipped.as_deref(),
                Some("list_failed" | "session_lookup_failed" | "volume_unmounted")
            ) {
            RETRY_INTERVAL_MS
        } else if !report.forgotten.is_empty() || report.skipped.is_some() {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        };
        crate::warn_unrecorded(
            "schedule the JJ orphan workspace rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(interval).to_string()),
        );
        if let Ok(text) = serde_json::to_string(&report) {
            crate::warn_unrecorded(
                "record the JJ orphan workspace pass",
                self.store_ref().meta_set(SUMMARY_KEY, &text),
            );
        }
        crate::phase_telemetry::attach(
            "jj_orphan_workspaces",
            serde_json::json!({
                "examined": report.examined,
                "orphans": report.orphans.len(),
                "forgotten": report.forgotten.len(),
                "forget_batches": report.forget_batches,
                "kept_by_reason": report.kept_by_reason,
                "skipped": report.skipped,
                "failed": report.error.is_some(),
            }),
        );
        Some(report)
    }

    /// What a pass would forget now, without forgetting anything: the JJ
    /// listing is a read (`--ignore-working-copy --at-op @`).
    pub fn jj_orphan_workspace_report(&self) -> JjOrphanWorkspaceReport {
        let per_pass = configured_per_pass(self.main_root());
        let mut report = self.jj_orphan_workspace_pass(per_pass, true);
        report.last_removal_forget_failure =
            std::fs::read_to_string(self.main_root().join(crate::vcs::LAST_FORGET_FAILURE_FILE))
                .ok()
                .map(|text| text.trim_end().to_string())
                .filter(|text| !text.is_empty());
        report
    }

    /// The checkout paths that may still come back with their JJ workspace:
    /// those of open sessions (active, idle or stale) whose checkout is not
    /// recorded as parked or moved into the trash by retirement. A closed
    /// session's checkout is only ever removed, and a parked or retired one
    /// is restored as a plain Git worktree without `.jj`, so none of them
    /// keeps its old workspace. An unreadable record removes nothing from the
    /// owners (every open session then keeps its path) and is counted.
    fn live_session_paths(&self) -> Result<Vec<PathBuf>, String> {
        let open = self
            .store_ref()
            .open_session_worktree_paths()
            .map_err(|error| error.to_string())?;
        let mut released =
            crate::broker::parked_session_ids_in(self.store_ref()).unwrap_or_else(|| {
                crate::phase_telemetry::add("jj_orphan_park_record_unreadable", Duration::ZERO);
                BTreeSet::new()
            });
        match crate::broker::retirement_trashed_session_ids_in(self.store_ref()) {
            Some(trashed) => released.extend(trashed),
            None => crate::phase_telemetry::add(
                "jj_orphan_retirement_record_unreadable",
                Duration::ZERO,
            ),
        }
        Ok(open
            .into_iter()
            .filter(|(id, _)| !released.contains(id))
            .map(|(_, path)| PathBuf::from(path))
            .collect())
    }

    fn jj_orphan_workspace_pass(&self, per_pass: usize, dry_run: bool) -> JjOrphanWorkspaceReport {
        let mut report = JjOrphanWorkspaceReport {
            at: crate::clock::epoch_ms(),
            dry_run,
            per_pass,
            ..JjOrphanWorkspaceReport::default()
        };
        if !self.main_root().join(".jj").is_dir() {
            report.skipped = Some("not_a_jj_repository".into());
            return report;
        }
        let workspaces = match list_workspaces(self.main_root()) {
            Ok(workspaces) => workspaces,
            Err(error) => {
                report.skipped = Some("list_failed".into());
                report.error = Some(error);
                return report;
            }
        };
        let probe = match self.live_session_paths() {
            Ok(paths) => HostProbe::new(paths),
            Err(error) => {
                report.skipped = Some("session_lookup_failed".into());
                report.error = Some(error);
                return report;
            }
        };
        plan(&workspaces, &probe, &mut report);
        if dry_run || report.orphans.is_empty() {
            return report;
        }
        let sessions = || self.live_session_paths();
        let mut forgetter = JjForgetter {
            main_root: self.main_root(),
            sessions: &sessions,
        };
        forget_orphans(
            &probe,
            &mut forgetter,
            per_pass,
            Instant::now() + PASS_BUDGET,
            &mut report,
        );
        report
    }
}

#[cfg(test)]
mod tests;

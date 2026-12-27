//! The reports a retirement run returns.

use super::*;

/// What one retirement run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckoutRetirementReport {
    pub examined: usize,
    pub retired_clean: usize,
    /// Checkouts removed past their deadline.
    pub retired_forced: usize,
    /// The run's open-file observation could not be taken completely: the
    /// lap stopped at the checkout that needed it, and the run is retried
    /// soon instead of keeping every later checkout as unknown.
    pub process_use_unavailable: bool,
    pub kept: std::collections::BTreeMap<String, usize>,
    /// Kept checkouts not judged again this run (remembered keep, same key).
    pub keep_memo_skips: usize,
    /// Checkouts the closed lap judged this run.
    pub closed_examined: usize,
    /// Why the closed lap stopped: `deadline`, `lap_complete` (the cursor
    /// wrapped), `process_use_unknown`, `archive_deferred`,
    /// `volume_turn_unavailable`, `volume_turn_error`, `cut_short` or
    /// `inspection_deferred` (all judged again first by the next run); `not_reached_open_paths` when the open
    /// sessions' paths could not be resolved in time and the lap never ran.
    pub closed_stop: &'static str,
    /// The closed lap ran before the strip passes (a large closed backlog).
    pub closed_lap_first: bool,
    /// Open sessions whose paths the run resolved, and how long it took.
    pub open_sessions: usize,
    pub open_paths_ms: u64,
    /// Sessions whose checkout is in the trash, recorded as cleaned.
    pub reconciled_trashed: usize,
    pub lap_complete: bool,
    /// The lap over cleaned sessions' leftover folders reached its end.
    pub cleaned_lap_complete: bool,
    /// Of the retired checkouts, leftover folders of sessions already
    /// recorded as cleaned.
    pub retired_cleaned_leftovers: usize,
    /// Of all of the above, the closed adopted checkouts.
    pub adopted: AdoptedRetirementReport,
    pub trash: crate::checkout_trash::TrashDrainReport,
    /// How many times the open sessions' paths were resolved (once per run).
    pub open_path_resolutions: usize,
    /// The strip pass that ran before the judgement lap.
    pub strip: super::super::strip::CheckoutStripReport,
    /// The idle strip of open sessions that ran after it.
    pub idle_strip: super::super::strip_idle::IdleStripReport,
    /// What the park step did (see [`super::park`]).
    pub park: super::super::park::ParkReport,
    /// Session scratch directories retired (moved into the trash) or kept.
    pub scratch: super::super::scratch::ScratchRetireReport,
}

/// Progress kept across runs for `broker status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutRetirementProgress {
    pub trash_pending: usize,
    pub kept: usize,
    pub stalled_runs: u32,
    pub reported_trash_entries: Vec<String>,
    #[serde(default)]
    pub unrecognized_trash_entries: Vec<String>,
    /// Refs under `refs/aethyme/retired/` still pinning reflog-only commits.
    #[serde(default)]
    pub retired_pins: usize,
    /// Pending trash entries over a day old nothing but `gc apply` confirms.
    #[serde(default)]
    pub stale_pending_trash_entries: Vec<String>,
    /// The last run could not take its open-file observation.
    #[serde(default)]
    pub process_use_unavailable: bool,
    /// Trash entries the last deleter run left alone because a process
    /// still used them.
    #[serde(default)]
    pub trash_entries_in_use: usize,
    /// When the oldest trash entry still recorded after the last run was
    /// moved in (epoch ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_oldest_entry_ms: Option<i64>,
    /// Runs in a row after which more trash entries were recorded than after
    /// the run before.
    #[serde(default)]
    pub trash_growing_runs: u32,
    /// Names of the trash entries the last deleter run passed over because
    /// a process still used them (at most 256). The next run leaves them out
    /// of its backlog decision.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trash_in_use_entries: Vec<String>,
    /// The last run's strip pass (regenerable directories renamed out of
    /// closed checkouts).
    #[serde(default)]
    pub strip: super::super::strip::CheckoutStripProgress,
}

/// Run Git in `dir`, bounded by the general Git limit, and return stdout.
pub(in super::super) fn run_git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::git::git_command();
    command.args(args).current_dir(dir);
    match crate::bounded_output::output_limited(
        &mut command,
        crate::git::git_timeout(),
        64 * 1024 * 1024,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(_) => Err(format!("git {}: stopped at its limit", args.join(" "))),
        Err(error) => Err(format!("git {}: {error}", args.join(" "))),
    }
}

/// The key a remembered keep is bound to: the checkout's HEAD and index
/// modification time, read from its files.
pub(super) fn checkout_keep_key(worktree: &Path) -> Option<String> {
    let Some(git_dir) = crate::git::checked_worktree_git_dir(worktree)
        .ok()
        .flatten()
    else {
        // A folder with no usable Git registration (its `.git` file is gone
        // or names a missing directory): its own modification time, which
        // changes when an entry is added or removed at its top.
        let modified = std::fs::symlink_metadata(worktree)
            .and_then(|metadata| metadata.modified())
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        return Some(format!("unregistered:{modified}"));
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let index_mtime = std::fs::metadata(git_dir.join("index"))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(format!("{}:{index_mtime}", head.trim()))
}

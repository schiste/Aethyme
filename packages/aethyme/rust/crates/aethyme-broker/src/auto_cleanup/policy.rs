//! The auto-cleanup policy and how it is loaded.

use super::*;

/// `[cleanup]` key: turn off the ref-backlog lane (`ref_backlog.rs`).
pub(crate) const PRUNE_STALE_GIT_LITTER_KEY: &str = "prune_stale_git_litter";

/// Every key `[cleanup]` may hold, whichever reader consumes it: the one
/// list both [`AutoCleanupPolicy`]'s parser (which refuses any other key)
/// and `certify`'s known-key table use.
pub(crate) const CLEANUP_CONFIG_KEYS: &[&str] = &[
    "auto_remove",
    "strict",
    "ignored_directory_sweep",
    "regenerable",
    "keep",
    crate::gc::unattended_pacing::UNLINK_RATE_CONFIG_KEY,
    ABANDONED_OPERATION_CONFIG_KEY,
    RECOVERY_ARCHIVE_BOUND_CONFIG_KEY,
    VENV_MARKERS_CONFIG_KEY,
    IDLE_STRIP_CONFIG_KEY,
    "delete_merged_session_branches",
    PRUNE_STALE_GIT_LITTER_KEY,
    crate::jj_op_history::KEEP_CONFIG_KEY,
    crate::jj_orphan_workspaces::CONFIG_KEY,
    crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS.key,
    crate::cleanup_whole_setting::PRUNE_DEAD_REGISTRATIONS.key,
    crate::stale_session_policy::LANDED_KEY,
    crate::stale_session_policy::PUSHED_KEY,
    crate::stale_session_policy::UNPUSHED_KEY,
    crate::stale_session_policy::NOTICE_KEY,
    crate::stale_session_policy::AUTO_CLOSE_KEY,
    crate::stale_session_policy::RESCUE_KEY,
];

/// `[cleanup]` in `.aethyme/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCleanupPolicy {
    /// On by default. `false` turns automatic checkout removal off.
    pub auto_remove: bool,
    /// Require a checkout with no ignored leftovers. Otherwise only recognized
    /// or configured build-output directories are disposable.
    pub strict: bool,
    /// Allow the background artifact sweep to reclaim arbitrary Git-ignored
    /// directory roots in retained closed checkouts. Defaults off so existing
    /// checkouts keep the whole-worktree grace unless an operator enables this
    /// in-place cleanup lane after its host protocol is ready.
    pub ignored_directory_sweep: bool,
    /// Extra globs, relative to the worktree root, that count as regenerable
    /// in addition to [`BUILT_IN_REGENERABLE`].
    pub regenerable: Vec<String>,
    /// Globs matched against the worktree path, or its final component, that
    /// are never removed automatically.
    pub keep: Vec<String>,
}

impl Default for AutoCleanupPolicy {
    fn default() -> Self {
        Self {
            auto_remove: true,
            strict: false,
            ignored_directory_sweep: false,
            regenerable: Vec::new(),
            keep: Vec::new(),
        }
    }
}

impl AutoCleanupPolicy {
    /// Read `[cleanup]`. A missing file or table is the default policy; an
    /// unreadable one is an error, which the sweep turns into "removal off"
    /// rather than guessing what the operator meant.
    ///
    /// The detached worker reads it from the default branch when its run
    /// resolved so (the `cleanup_config` module); everything else reads the
    /// primary checkout's working copy.
    pub fn load(main_root: &Path) -> Result<Self, String> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return Ok(Self::default());
        };
        Self::from_config_toml(&path, &text)
    }
}

//! The options of an attempt, and making one.

use super::*;

impl AttemptOptions {
    /// Before a command: one bounded step, no fetch.
    pub(crate) fn foreground(config: &SyncConfig, allow_dirty: bool) -> Self {
        Self {
            allow_move: config.auto_sync,
            allow_dirty,
            allow_filters: config.allow_filters,
            max_steps: 1,
            deadline: None,
            step_max_paths: STEP_MAX_CHANGED_PATHS,
            regenerable_outputs: config.regenerable_outputs.clone(),
        }
    }

    /// The background worker: bounded steps until a time budget runs out.
    pub(crate) fn worker(config: &SyncConfig) -> Self {
        Self {
            allow_move: config.auto_sync,
            allow_dirty: true,
            allow_filters: config.allow_filters,
            max_steps: WORKER_MAX_STEPS,
            deadline: Some(Instant::now() + WORKER_STEP_BUDGET),
            step_max_paths: STEP_MAX_CHANGED_PATHS,
            regenerable_outputs: config.regenerable_outputs.clone(),
        }
    }
}

/// Attempt to fast-forward the primary checkout at `main_root`. Never
/// fetches.
pub(crate) fn attempt(checkout: &GitRepo, main_root: &Path, options: AttemptOptions) -> Attempt {
    attempt_with(checkout, main_root, options, &mut || true)
}

//! Logs, variables and hooks of a driver call.

use super::DriverContext;
use crate::environments::exec::{self};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

impl DriverContext<'_> {
    /// The runtime log: what the started process prints.
    pub fn log(&self) -> PathBuf {
        self.phase_log(super::super::logs::RUN_PHASE)
    }

    /// The log of one hook phase (`build`, `provision`, ...), beside the
    /// runtime log so a long build never buries the server's output (#1522).
    /// An unknown phase shares the runtime log.
    pub fn phase_log(&self, phase: &str) -> PathBuf {
        let phase = if super::super::logs::HOOK_PHASES.contains(&phase) {
            phase
        } else {
            super::super::logs::RUN_PHASE
        };
        self.directory.join(super::super::logs::phase_file_name(
            &self.component.name,
            phase,
        ))
    }

    pub fn vars(&self) -> BTreeMap<String, String> {
        exec::environment_variables(
            self.environment,
            self.component,
            self.bindings,
            self.attempt,
        )
    }

    pub(super) fn cwd(&self) -> &Path {
        &self.bindings.worktree
    }
}

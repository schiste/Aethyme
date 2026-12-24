//! Retention and per-phase log names.

use super::{
    DEFAULT_LOG_KEEP, HOOK_PHASES, LOG_CAP_BYTES, LogRetention, RUN_PHASE, environment_directory,
    environments_directory,
};
use crate::environments::validate::valid_name;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

impl Default for LogRetention {
    fn default() -> Self {
        Self {
            max_bytes: LOG_CAP_BYTES,
            keep: DEFAULT_LOG_KEEP,
        }
    }
}

/// This host's retention, read once per process from the host
/// `environments.toml` (a long-lived supervisor picks up a change on its next
/// start). An unreadable file is the default.
pub fn retention() -> LogRetention {
    static RETENTION: OnceLock<LogRetention> = OnceLock::new();
    *RETENTION.get_or_init(|| {
        environments_directory()
            .map(|root| super::super::host_file_beside(&root).logs.retention())
            .unwrap_or_default()
    })
}

/// `<component>.log` for the runtime, `<component>.<phase>.log` for a hook.
pub fn phase_file_name(component: &str, phase: &str) -> String {
    if phase == RUN_PHASE {
        format!("{component}.log")
    } else {
        format!("{component}.{phase}.log")
    }
}

pub fn phase_log_path(root: &Path, env_id: &str, component: &str, phase: &str) -> Option<PathBuf> {
    if !valid_name(component) || !(phase == RUN_PHASE || HOOK_PHASES.contains(&phase)) {
        return None;
    }
    environment_directory(root, env_id).map(|d| d.join(phase_file_name(component, phase)))
}

//! Where environment logs live.

use super::{ENVIRONMENTS_DIRECTORY, RUN_PHASE, phase_log_path};
use crate::environments::store::valid_env_id;
use std::path::{Path, PathBuf};

pub fn environments_directory() -> Option<PathBuf> {
    crate::host_state::default_host_state_dir().map(|d| d.join(ENVIRONMENTS_DIRECTORY))
}

/// The environment's private directory. `None` for anything that is not a
/// well-formed id, so an id can never escape the directory.
pub fn environment_directory(root: &Path, env_id: &str) -> Option<PathBuf> {
    valid_env_id(env_id).then(|| root.join(env_id))
}

pub fn log_path(root: &Path, env_id: &str, component: &str) -> Option<PathBuf> {
    phase_log_path(root, env_id, component, RUN_PHASE)
}

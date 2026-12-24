//! Lease grant files of an environment.

use super::LifecycleError;
use crate::resources::HostResourceGrant;
use std::path::{Path, PathBuf};

fn grant_path(root: &Path, env_id: &str, name: &str) -> PathBuf {
    root.join(env_id).join(name)
}

pub(in crate::environments) fn write_grant(
    root: &Path,
    env_id: &str,
    name: &str,
    grant: &HostResourceGrant,
) -> Result<(), LifecycleError> {
    let directory = root.join(env_id);
    std::fs::create_dir_all(&directory).map_err(|e| LifecycleError::Io(e.to_string()))?;
    crate::host_state::protect_host_state_path(&directory, true)
        .map_err(|e| LifecycleError::Io(e.to_string()))?;
    let path = directory.join(name);
    let text = serde_json::to_vec(grant).map_err(|e| LifecycleError::Io(e.to_string()))?;
    std::fs::write(&path, text).map_err(|e| LifecycleError::Io(e.to_string()))?;
    crate::host_state::protect_host_state_path(&path, false)
        .map_err(|e| LifecycleError::Io(e.to_string()))?;
    Ok(())
}

pub(super) fn remove_grant(root: &Path, env_id: &str, name: &str) {
    match std::fs::remove_file(grant_path(root, env_id, name)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            crate::warn_unrecorded(&format!("remove {name}"), Err::<(), _>(error))
        }
        _ => {}
    }
}

pub fn read_grant(root: &Path, env_id: &str, name: &str) -> Option<HostResourceGrant> {
    let text = std::fs::read(grant_path(root, env_id, name)).ok()?;
    serde_json::from_slice(&text).ok()
}

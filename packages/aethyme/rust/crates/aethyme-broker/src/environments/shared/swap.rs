//! The swap-in-progress marker.

use super::{SWAP_MARKER, SWAP_MARKER_TTL_MS, SwapGuard, SwapOwner, io};
use crate::environments::lifecycle::{LifecycleError, now_ms};
use std::io::{self};
use std::path::Path;

/// Whether a live redeploy is swapping the environment. A marker left by a
/// redeployer that died (crash, SIGKILL, reboot) does not count, so the proxy
/// never holds requests forever behind it.
pub fn swap_in_progress(root: &Path, env_id: &str) -> bool {
    let Some(directory) = super::super::logs::environment_directory(root, env_id) else {
        return false;
    };
    let Ok(bytes) = std::fs::read(directory.join(SWAP_MARKER)) else {
        return false;
    };
    match serde_json::from_slice::<SwapOwner>(&bytes) {
        Ok(SwapOwner {
            pid,
            start_time: Some(start_time),
            ..
        }) => crate::gates::process_start_time(pid) == Some(start_time),
        Ok(owner) => now_ms() - owner.at < SWAP_MARKER_TTL_MS,
        Err(_) => false,
    }
}

impl SwapGuard {
    pub(super) fn begin(root: &Path, env_id: &str) -> Result<Self, LifecycleError> {
        let directory = super::super::logs::environment_directory(root, env_id)
            .ok_or_else(|| io("not an environment id"))?;
        std::fs::create_dir_all(&directory).map_err(io)?;
        let path = directory.join(SWAP_MARKER);
        let pid = std::process::id() as i32;
        let owner = SwapOwner {
            pid,
            start_time: crate::gates::process_start_time(pid),
            at: now_ms(),
        };
        std::fs::write(&path, serde_json::to_vec(&owner).map_err(io)?).map_err(io)?;
        Ok(Self { path })
    }
}

impl Drop for SwapGuard {
    fn drop(&mut self) {
        crate::warn_unrecorded("remove the swap marker", std::fs::remove_file(&self.path));
    }
}

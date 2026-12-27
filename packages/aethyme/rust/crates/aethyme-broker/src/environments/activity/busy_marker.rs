//! Busy markers held by processes using an environment.

use super::{BUSY_DIRECTORY, BusyMarker, env_dir};
use crate::environments::identity::ProcessIdentity;
use std::fs;
use std::path::Path;

impl BusyMarker {
    /// Mark `pid` busy for this environment until the marker is dropped.
    pub fn register(root: &Path, env_id: &str, pid: i32) -> std::io::Result<Self> {
        let identity = ProcessIdentity::capture(pid).ok_or_else(|| {
            std::io::Error::other(format!("process {pid} has no readable identity"))
        })?;
        let directory = env_dir(root, env_id)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an environment id")
            })?
            .join(BUSY_DIRECTORY);
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{}-{}", identity.pid, identity.start_time));
        fs::write(
            &path,
            serde_json::to_vec(&identity).map_err(std::io::Error::other)?,
        )?;
        Ok(Self { path })
    }
}

impl Drop for BusyMarker {
    fn drop(&mut self) {
        crate::warn_unrecorded("remove a busy marker", fs::remove_file(&self.path));
    }
}

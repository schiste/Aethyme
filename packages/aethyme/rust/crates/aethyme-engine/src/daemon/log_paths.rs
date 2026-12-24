//! The client side of the daemon socket.

use super::*;

/// Compute the logfile path inside the repo's `.aethyme/` directory.
pub fn logfile_path_for(repo: &Path) -> PathBuf {
    logfile_path_for_identity(repo, &runtime_build_identity())
}

pub fn logfile_path_for_identity(repo: &Path, _identity: &str) -> PathBuf {
    repo.join(".aethyme").join("engine-daemon.log")
}

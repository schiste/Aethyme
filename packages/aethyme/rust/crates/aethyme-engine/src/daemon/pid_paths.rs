//! The client side of the daemon socket.

use super::*;

fn runtime_identity_suffix(identity: &str) -> String {
    let digest = Sha256::digest(identity.as_bytes());
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Compute the pidfile path inside the repo's `.aethyme/` directory.
pub fn pidfile_path_for(repo: &Path) -> PathBuf {
    pidfile_path_for_identity(repo, &runtime_build_identity())
}

pub fn pidfile_path_for_identity(repo: &Path, identity: &str) -> PathBuf {
    repo.join(".aethyme").join(format!(
        "engine-daemon-{}.pid",
        runtime_identity_suffix(identity)
    ))
}

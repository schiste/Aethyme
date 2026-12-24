//! The client side of the daemon socket.

use super::*;

/// Compute the unix socket path for `repo`.
///
/// macOS caps AF_UNIX paths at ~104 bytes, so the default socket lives in
/// `$TMPDIR/aethyme` keyed by a stable hash of the resolved repo path and full
/// runtime build identity. Sandboxed
/// runners can set `AETHYME_ENGINE_SOCKET_DIR` to a writable short path such as
/// `/tmp/aethyme-engine-sockets`; the client and detached daemon both resolve
/// this function, so the override stays in sync across process boundaries.
pub fn socket_path_for(repo: &Path) -> PathBuf {
    socket_path_for_identity(repo, &runtime_build_identity())
}

/// Compute the socket for a specific immutable daemon identity. Readiness
/// checks use this with the caller's embedded identity, while the server uses
/// its own compiled identity through [`socket_path_for`].
pub fn socket_path_for_identity(repo: &Path, identity: &str) -> PathBuf {
    socket_path_in_dir(repo, &socket_dir(), identity)
}

fn socket_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("AETHYME_ENGINE_SOCKET_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        return dir;
    }
    let tmp = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    tmp.join(SOCKET_DIR_NAME)
}

pub(super) fn socket_path_in_dir(repo: &Path, socket_dir: &Path, identity: &str) -> PathBuf {
    let canonical = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    hasher.update([0]);
    hasher.update(ENGINE_PROTOCOL_VERSION.to_le_bytes());
    hasher.update([0]);
    hasher.update(identity.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    socket_dir.join(format!("{SOCKET_PREFIX}{hex}.sock"))
}

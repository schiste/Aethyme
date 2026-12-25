//! What makes a remembered answer still valid.

use super::*;

pub(super) fn git_entry(root: &Path) -> Option<GitEntry> {
    let metadata = std::fs::symlink_metadata(root.join(".git")).ok()?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let identity = (0, 0);
    Some(GitEntry {
        file_type: metadata.file_type(),
        identity,
        file: (!metadata.is_dir()).then(|| (metadata.modified().ok(), metadata.len())),
    })
}

/// Git reads these from the environment, and they change the answers.
pub(in super::super) fn environment_allows_memory() -> bool {
    std::env::var_os("GIT_DIR").is_none()
        && std::env::var_os("GIT_WORK_TREE").is_none()
        && std::env::var_os("GIT_COMMON_DIR").is_none()
}

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    if ENABLED_ON_THIS_THREAD.with(std::cell::Cell::get) {
        return true;
    }
    ENABLED.load(Ordering::Relaxed)
}

pub(super) fn with_memory<T>(use_memory: impl FnOnce(&mut Memory) -> T) -> Option<T> {
    if !enabled() || !environment_allows_memory() {
        return None;
    }
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    let mut memory = MEMORY.get_or_init(Mutex::default).lock().ok()?;
    Some(use_memory(&mut memory))
}

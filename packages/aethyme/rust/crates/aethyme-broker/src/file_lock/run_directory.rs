//! The run directory and task context cache.

use super::*;

/// The primary repository's real `.aethyme/run` directory, created if absent
/// and refused when it is a symlink or escapes the repository.
pub(crate) fn repository_run_directory(main_root: &Path) -> io::Result<std::path::PathBuf> {
    repository_runtime_directory(main_root)
}

pub(crate) fn ensure_task_context_cache(main_root: &Path) -> io::Result<PathBuf> {
    let root = repository_runtime_directory(main_root)?.join("start-context");
    ensure_real_directory(&root)?;
    ensure_real_directory(&root.join(".aethyme"))?;
    Ok(root)
}

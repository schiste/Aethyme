//! Where the registry lives and how its records are keyed.

use super::*;

pub(super) fn registry_directory(host_operation_database: &Path) -> io::Result<PathBuf> {
    let parent = host_operation_database
        .parent()
        .ok_or_else(|| invalid("host operation database has no parent"))?;
    let name = host_operation_database
        .file_name()
        .ok_or_else(|| invalid("host operation database has no filename"))?;
    Ok(parent.join(format!(
        "worktree-roots-{:x}",
        Sha256::digest(name.as_encoded_bytes())
    )))
}

pub(crate) fn registry_path(host_operation_database: &Path) -> io::Result<PathBuf> {
    Ok(registry_directory(host_operation_database)?.join("registry.sqlite3"))
}

pub(super) fn record_key(root: &Path) -> String {
    format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()))
}

pub(super) fn regular_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(invalid("worktree registry is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(invalid("worktree registry has multiple hard links"));
        }
    }
    Ok(())
}

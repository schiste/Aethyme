//! Reading and atomically replacing active graph files.

use super::*;

pub(super) fn atomic_replace(
    target: &Path,
    file: &GraphFileBytes,
    digest: &str,
) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "graph output has no parent directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("create graph output directory: {error}"))?;
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "graph output filename is not UTF-8".to_string())?;
    let temporary = parent.join(format!(".{name}.aethyme-{}.tmp", short(digest)));
    if temporary.exists() {
        std::fs::remove_file(&temporary)
            .map_err(|error| format!("remove stale graph temporary file: {error}"))?;
    }
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("create graph temporary file: {error}"))?;
    output
        .write_all(&file.bytes)
        .map_err(|error| format!("write graph temporary file: {error}"))?;
    output
        .sync_all()
        .map_err(|error| format!("sync graph temporary file: {error}"))?;
    set_mode(&temporary, &file.mode)?;
    std::fs::rename(&temporary, target)
        .map_err(|error| format!("replace graph output {}: {error}", target.display()))?;
    sync_parent(target)
}

pub(super) fn read_active_file(
    repo: &Path,
    relative: &str,
) -> Result<Option<GraphFileBytes>, String> {
    let path = repo.join(relative);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect graph output {relative}: {error}")),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("graph output {relative} must be a regular file"));
    }
    let bytes =
        std::fs::read(&path).map_err(|error| format!("read graph output {relative}: {error}"))?;
    Ok(Some(GraphFileBytes {
        bytes,
        mode: file_mode(&metadata),
    }))
}

pub(super) fn active_path_matches(
    repo: &Path,
    relative: &str,
    proposed: Option<&GraphFileBytes>,
) -> Result<bool, String> {
    let active = read_active_file(repo, relative)?;
    Ok(same_file(active.as_ref(), proposed))
}

pub(super) fn sync_parent(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "managed graph path has no parent".to_string())?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("sync graph directory {}: {error}", parent.display()))
}

//! Creating archive directories and files exclusively.

use super::*;

pub(super) fn create_exclusive_archive_directory(
    parent: &Path,
    name: &str,
) -> Result<PathBuf, String> {
    require_real_directory(parent)?;
    if !is_contained_relative(name) || name.contains('/') {
        return Err("archive staging directory name is invalid".into());
    }
    let path = parent.join(name);
    std::fs::create_dir(&path)
        .map_err(|error| format!("cannot exclusively create {}: {error}", path.display()))?;
    require_real_directory(&path)?;
    Ok(path)
}

pub(super) fn ensure_archive_directory(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    require_real_directory(root)?;
    if relative.as_os_str().is_empty() {
        return Ok(root.to_path_buf());
    }
    if relative
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!(
            "archive directory path is not contained: {}",
            relative.display()
        ));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("archive directory path is not contained".into());
        };
        current.push(name);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(format!(
                        "archive parent is not a real directory: {}",
                        current.display()
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => {
                        return Err(format!(
                            "cannot create archive directory {}: {error}",
                            current.display()
                        ));
                    }
                }
                require_real_directory(&current)?;
            }
            Err(error) => {
                return Err(format!(
                    "cannot inspect archive directory {}: {error}",
                    current.display()
                ));
            }
        }
    }
    Ok(current)
}

pub(super) fn create_new_archive_file(
    root: &Path,
    relative: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let (path, mut file) = create_new_archive_file_handle(root, relative)?;
    file.write_all(bytes)
        .map_err(|error| format!("cannot write archive file {}: {error}", path.display()))?;
    file.sync_all()
        .map_err(|error| format!("cannot sync archive file {}: {error}", path.display()))?;
    Ok(path)
}

pub(super) fn create_new_archive_file_handle(
    root: &Path,
    relative: &str,
) -> Result<(PathBuf, std::fs::File), String> {
    if !is_contained_relative(relative) {
        return Err(format!("archive file path is not contained: {relative:?}"));
    }
    let relative_path = Path::new(relative);
    let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
    let parent = ensure_archive_directory(root, parent)?;
    let name = relative_path
        .file_name()
        .ok_or_else(|| format!("archive file path has no name: {relative:?}"))?;
    let path = parent.join(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&path)
        .map_err(|error| format!("cannot create archive file {}: {error}", path.display()))?;
    Ok((path, file))
}

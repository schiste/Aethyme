//! The paths whose change reruns this script.

use super::*;

pub(super) fn add_file_watch(
    path: &Path,
    allow_missing: bool,
    watches: &mut BTreeSet<PathBuf>,
) -> Option<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => {
            watches.insert(path.to_path_buf());
            Some(())
        }
        Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound => {
            watches.insert(path.to_path_buf());
            Some(())
        }
        _ => None,
    }
}

pub(super) fn add_tracked_files(repo_root: &Path, watches: &mut BTreeSet<PathBuf>) -> Option<()> {
    let output = git_stdout_bounded(
        repo_root,
        &["ls-files", "--cached", "--full-name", "-z"],
        MAX_TRACKED_LIST_BYTES,
    )?;
    if !output.is_empty() && output.last() != Some(&0) {
        return None;
    }

    let mut count = 0usize;
    for name in output
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        count += 1;
        if count > MAX_TRACKED_PATHS {
            return None;
        }
        let name = std::str::from_utf8(name).ok()?;
        if name.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
            return None;
        }
        let relative = Path::new(name);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return None;
        }

        let components: Vec<_> = relative.components().collect();
        if components.is_empty() {
            return None;
        }
        let mut parent = repo_root.to_path_buf();
        for component in components.iter().take(components.len() - 1) {
            parent.push(component.as_os_str());
            let metadata = fs::symlink_metadata(&parent).ok()?;
            if !metadata.file_type().is_dir() {
                return None;
            }
        }

        let path = repo_root.join(relative);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !metadata.file_type().is_file() {
            // Gitlinks, symlinks, and special files use the conservative
            // fallback instead of making Cargo recursively scan them.
            return None;
        }
        watches.insert(path);
    }
    Some(())
}

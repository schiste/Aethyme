//! Index entries with their tags, and what is on disk.

use super::*;

pub(in super::super) fn tagged_index_paths(
    bytes: &[u8],
    wanted_tag: u8,
) -> Result<Vec<&[u8]>, GitError> {
    let entries = nul_terminated_paths(bytes, "ls-files -t")?;
    let mut paths = Vec::new();
    for entry in entries {
        if entry.len() < 3 || entry[1] != b' ' {
            return Err(GitError::UntrustedOutput {
                detail: "git ls-files -t returned a malformed index entry".into(),
            });
        }
        match entry[0] {
            b'H' | b'S' => {}
            tag => {
                return Err(GitError::UntrustedOutput {
                    detail: format!("git ls-files -t returned unexpected index tag {tag:?}"),
                });
            }
        }
        if entry[0] == wanted_tag {
            paths.push(&entry[2..]);
        }
    }
    Ok(paths)
}

pub(in super::super) fn missing_worktree_path_list(
    root: &Path,
    paths: &[&[u8]],
) -> Result<Vec<u8>, GitError> {
    let mut missing = Vec::new();
    for path in paths {
        if !worktree_path_exists_or_is_obstructed(root, path)? {
            missing.extend_from_slice(path);
            missing.push(0);
        }
    }
    Ok(missing)
}

fn worktree_path_exists_or_is_obstructed(root: &Path, path: &[u8]) -> Result<bool, GitError> {
    #[cfg(unix)]
    let relative = Path::new(std::ffi::OsStr::from_bytes(path));
    #[cfg(not(unix))]
    let relative = Path::new(
        std::str::from_utf8(path).map_err(|_| GitError::UntrustedOutput {
            detail: "cannot inspect a non-UTF-8 Git path on this platform".into(),
        })?,
    );

    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                Component::CurDir
                    | Component::ParentDir
                    | Component::RootDir
                    | Component::Prefix(_)
            )
        })
    {
        return Err(GitError::UntrustedOutput {
            detail: "Git index contains an unsafe absolute or parent path".into(),
        });
    }

    let mut candidate = root.to_path_buf();
    let component_count = relative.components().count();
    for (index, component) in relative.components().enumerate() {
        candidate.push(component.as_os_str());
        match fs::symlink_metadata(&candidate) {
            Ok(metadata) if index + 1 < component_count => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Ok(true);
                }
            }
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => return Ok(true),
            Err(source) => {
                return Err(GitError::Spawn {
                    args: format!("inspect sparse checkout path {}", candidate.display()),
                    source,
                });
            }
        }
    }
    Ok(false)
}

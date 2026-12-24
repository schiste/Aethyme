//! Keeping one output path inside the repository and off links.

use std::fs;
use std::io;
use std::path::{Component, Path};

use super::refused;

/// Check each existing output component without following symbolic links.
/// Recheck immediately before each filesystem mutation. This does not promise
/// atomic exclusion against an uncooperative process replacing a parent path.
pub(crate) fn ensure_output_path(repo_root: &Path, target: &Path) -> io::Result<()> {
    let relative = target
        .strip_prefix(repo_root)
        .map_err(|_| refused("output escapes repository"))?;
    let mut path = repo_root.canonicalize()?;
    let components = relative.components().collect::<Vec<_>>();
    if components.len() > 1024 {
        return Err(refused("output path exceeds component budget"));
    }
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(name) = component else {
            return Err(refused("output path contains a non-normal component"));
        };
        path.push(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink()
                    || (index + 1 < components.len() && !metadata.is_dir())
                    || (index + 1 == components.len() && !metadata.is_file() && !metadata.is_dir())
                {
                    return Err(refused("output path contains a link or unsupported file"));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

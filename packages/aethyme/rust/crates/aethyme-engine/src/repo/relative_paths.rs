//! Repository-relative paths.

use super::*;

pub fn relative_string(root: &Path, path: &Path) -> Result<String, String> {
    path.strip_prefix(root)
        .map(|relative| normalize_path(relative.to_path_buf()))
        .map_err(|err| format!("Failed to relativize {}: {err}", path.display()))
}

fn normalize_path(path: PathBuf) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

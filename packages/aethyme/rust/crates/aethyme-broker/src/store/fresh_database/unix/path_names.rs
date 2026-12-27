//! Database and sibling path names.

use super::*;

pub(super) fn absolute_path(path: &Path) -> Result<PathBuf, BrokerError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|source| io_error(path, source))
    }
}

pub(super) fn sibling_path(parent: &Path, filename: &std::ffi::OsStr, suffix: &str) -> PathBuf {
    let mut name = OsString::from(filename);
    name.push(suffix);
    parent.join(name)
}

pub(super) fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

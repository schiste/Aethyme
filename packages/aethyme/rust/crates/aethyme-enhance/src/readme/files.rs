//! Bounded reads and atomic publication of the README.

use super::*;

pub(in crate::readme) static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(in crate::readme) const MAX_README_BYTES: u64 = 4 * 1024 * 1024;

pub(in crate::readme) fn read_bounded(path: &Path) -> Result<String, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_README_BYTES {
        return Err(format!(
            "{}: README must be a regular file no larger than 4 MiB",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_README_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_README_BYTES {
        return Err("README grew beyond the 4 MiB limit while reading".into());
    }
    String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub(in crate::readme) fn readme_path(repo: &Path) -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    for entry in fs::read_dir(repo).map_err(|e| format!("{}: {e}", repo.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "readme" | "readme.md" | "readme.markdown" | "readme.rst" | "readme.txt"
        ) {
            candidates.push(entry.path());
        }
    }
    match candidates.len() {
        0 => Ok(repo.join("README.md")),
        1 => Ok(candidates.remove(0)),
        _ => Err("multiple README files found; select one primary README before refreshing skill guidance".into()),
    }
}

// A recheck cannot reserve a previously absent path. Publish a complete
// file in one operation that refuses a concurrent creator.
pub(in crate::readme) fn publish(
    temporary: &Path,
    path: &Path,
    replace: bool,
) -> Result<(), String> {
    if replace {
        return fs::rename(temporary, path).map_err(|e| format!("{}: {e}", path.display()));
    }
    fs::hard_link(temporary, path).map_err(|e| format!("{}: {e}", path.display()))?;
    fs::remove_file(temporary).map_err(|e| format!("{}: {e}", temporary.display()))
}

//! Reading real directory entries.

use super::*;

pub(super) fn modified_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(elapsed.as_millis()).ok()
}

/// Whether every component of `relative` under the project directory is a
/// real directory. `Ok(false)` when one is missing. A symlinked or
/// non-directory component is reported in `unknown` and also gives
/// `Ok(false)`: reclamation never follows a link out of the store.
pub(super) fn real_dir(
    store: &CollaborationStore,
    relative: &str,
    unknown: &mut Vec<String>,
) -> Result<bool, GcError> {
    let mut path = store.project_dir().to_path_buf();
    let mut shown = String::new();
    for component in relative.split('/') {
        path.push(component);
        if !shown.is_empty() {
            shown.push('/');
        }
        shown.push_str(component);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                unknown.push(shown);
                return Ok(false);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(io(&path, source)),
        }
    }
    Ok(true)
}

/// The sorted entries of `relative`, if it is a real directory.
pub(super) fn real_dir_entries(
    store: &CollaborationStore,
    relative: &str,
    unknown: &mut Vec<String>,
) -> Result<Vec<PathBuf>, GcError> {
    if !real_dir(store, relative, unknown)? {
        return Ok(Vec::new());
    }
    let dir = store.project_dir().join(relative);
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|source| io(&dir, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|source| io(&dir, source))?;
    entries.sort();
    Ok(entries)
}

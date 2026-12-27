//! The generations of a view.

use super::*;

/// Try to hold `path` exclusively; `None` while anyone holds it.
pub(super) fn try_exclusive(path: &Path) -> Result<Option<File>, ViewError> {
    let file = open_lock(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(source)) => Err(ViewError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub(super) fn generations(view_dir: &Path) -> Result<Vec<u64>, ViewError> {
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(view_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(source) => {
            return Err(ViewError::Io {
                path: view_dir.to_path_buf(),
                source,
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(io(view_dir))?;
        if let Some(n) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("gen-"))
            .and_then(|n| n.parse().ok())
        {
            found.push(n);
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub(crate) fn current_generation(view_dir: &Path) -> Result<Option<u64>, ViewError> {
    let path = view_dir.join("CURRENT");
    match std::fs::read_to_string(&path) {
        Ok(text) => text
            .trim()
            .strip_prefix("gen-")
            .and_then(|n| n.parse().ok())
            .map(Some)
            .ok_or_else(|| ViewError::Corrupt {
                view: view_dir.display().to_string(),
                detail: format!("CURRENT holds {text:?}"),
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ViewError::Io { path, source }),
    }
}

pub(super) fn read_manifest(dir: &Path) -> Result<ViewManifest, ViewError> {
    let path = dir.join("manifest.json");
    let bytes = std::fs::read(&path).map_err(io(&path))?;
    serde_json::from_slice(&bytes).map_err(|error| ViewError::Corrupt {
        view: dir.display().to_string(),
        detail: error.to_string(),
    })
}

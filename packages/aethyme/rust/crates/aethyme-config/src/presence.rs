//! Which twins of a stem exist.

use super::*;

/// Whether `relpath` is any twin of `stem`.
#[must_use]
pub fn is_config_twin(relpath: &str, stem: &str) -> bool {
    validate_stem(stem).is_ok()
        && (config_stem_of(relpath) == Some(stem)
            || candidate_relpaths(stem)
                .iter()
                .any(|candidate| candidate == relpath))
}

/// Whether any twin of the stem exists as a regular file in dir.
///
/// This convenience predicate is best-effort. Use
/// [present_config_paths_checked] or [resolve_config_path] when the result
/// controls a configuration read or write.
#[must_use]
pub fn config_exists(dir: &Path, stem: &str) -> bool {
    present_config_paths_checked(dir, stem).is_ok_and(|paths| !paths.is_empty())
}

/// The twins of the stem present as files in dir.
///
/// This convenience listing is best-effort. Use
/// [present_config_paths_checked] or [resolve_config_path] for an
/// authoritative decision.
#[must_use]
pub fn present_config_paths(dir: &Path, stem: &str) -> Vec<PathBuf> {
    present_config_paths_checked(dir, stem).unwrap_or_default()
}

/// The twins of the stem present as regular files in dir, refusing symlinks,
/// other non-file entries, and metadata errors. Only a genuinely absent path
/// is ignored.
pub fn present_config_paths_checked(
    dir: &Path,
    stem: &str,
) -> Result<Vec<PathBuf>, ConfigSourceError> {
    validate_stem(stem)?;
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(ConfigSourceError::Read {
                path: dir.to_path_buf(),
                message: "configuration directory is not a real directory".into(),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(ConfigSourceError::Read {
                path: dir.to_path_buf(),
                message: error.to_string(),
            });
        }
    }
    let mut present = Vec::new();
    for name in candidate_file_names(stem) {
        let path = dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => present.push(path),
            Ok(_) => {
                return Err(ConfigSourceError::Read {
                    path,
                    message: "configuration candidate is not a regular file".into(),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ConfigSourceError::Read {
                    path,
                    message: error.to_string(),
                });
            }
        }
    }
    Ok(present)
}

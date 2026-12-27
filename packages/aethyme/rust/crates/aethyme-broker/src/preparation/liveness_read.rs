//! Bounded reads and runtime resolution.

use super::*;

pub(crate) fn read_bounded_regular_file_for_liveness(
    path: &Path,
    maximum_bytes: u64,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, PreparationError> {
    check_liveness_deadline(Some(deadline))?;
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            check_liveness_deadline(Some(deadline))?;
            return Ok(None);
        }
        Err(source) => {
            return Err(PreparationError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    check_liveness_deadline(Some(deadline))?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} is not a regular file", path.display()),
        });
    }
    if before.len() > maximum_bytes {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} exceeds its bounded read size", path.display()),
        });
    }
    let mut file = open_liveness_file(path).map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    let opened = file.metadata().map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    if !same_regular_file_version(&before, &opened) {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} changed during bounded read", path.display()),
        });
    }
    let mut bytes = Vec::with_capacity(usize::try_from(opened.len()).unwrap_or(0));
    let mut buffer = [0_u8; PREPARATION_CACHE_HASH_BUFFER_BYTES];
    loop {
        check_liveness_deadline(Some(deadline))?;
        let read = match file.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(PreparationError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        check_liveness_deadline(Some(deadline))?;
        if read == 0 {
            break;
        }
        if bytes.len().saturating_add(read) as u64 > maximum_bytes {
            return Err(PreparationError::LivenessIncomplete {
                reason: format!("{} grew beyond its bounded read size", path.display()),
            });
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    check_liveness_deadline(Some(deadline))?;
    let after_open = file.metadata().map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    let after_path = fs::symlink_metadata(path).map_err(|source| PreparationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    check_liveness_deadline(Some(deadline))?;
    if after_path.file_type().is_symlink()
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
        || bytes.len() as u64 != opened.len()
    {
        return Err(PreparationError::LivenessIncomplete {
            reason: format!("{} changed during bounded read", path.display()),
        });
    }
    Ok(Some(bytes))
}

pub(super) fn resolve_runtime_executable_before(
    root: &Path,
    program: &str,
    deadline: Option<Instant>,
) -> Result<Option<PathBuf>, PreparationError> {
    let path = Path::new(program);
    if path.components().count() > 1 {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        check_liveness_deadline(deadline)?;
        let is_file = candidate.is_file();
        check_liveness_deadline(deadline)?;
        return Ok(is_file.then_some(candidate));
    }
    let Some(search_path) = std::env::var_os("PATH") else {
        return Ok(None);
    };
    for directory in std::env::split_paths(&search_path) {
        check_liveness_deadline(deadline)?;
        let candidate = directory.join(program);
        let is_file = candidate.is_file();
        check_liveness_deadline(deadline)?;
        if is_file {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

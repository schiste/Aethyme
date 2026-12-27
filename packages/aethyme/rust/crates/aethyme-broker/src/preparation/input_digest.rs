//! The digest of the preparation inputs.

use super::*;

pub(super) fn preparation_input_digest(
    path: &Path,
    relative: &str,
    deadline: Option<Instant>,
) -> Result<(u64, [u8; 32]), PreparationError> {
    check_liveness_deadline(deadline)?;
    let before = fs::symlink_metadata(path).map_err(|_| PreparationError::InvalidInput {
        path: relative.to_owned(),
    })?;
    check_liveness_deadline(deadline)?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    let mut file = open_liveness_file(path).map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    let opened = file.metadata().map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    if !same_regular_file_version(&before, &opened) {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }

    let expected_len = opened.len();
    let mut length = 0_u64;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; PREPARATION_CACHE_HASH_BUFFER_BYTES];
    loop {
        check_liveness_deadline(deadline)?;
        let read = match file.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(PreparationError::Io {
                    path: relative.into(),
                    source,
                });
            }
        };
        check_liveness_deadline(deadline)?;
        if read == 0 {
            break;
        }
        length = length
            .checked_add(read as u64)
            .ok_or_else(|| PreparationError::InvalidInput {
                path: relative.to_owned(),
            })?;
        if length > expected_len {
            return Err(PreparationError::InvalidInput {
                path: relative.to_owned(),
            });
        }
        digest.update(&buffer[..read]);
    }
    if length != expected_len {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    let after_open = file.metadata().map_err(|source| PreparationError::Io {
        path: relative.into(),
        source,
    })?;
    check_liveness_deadline(deadline)?;
    let after_path = fs::symlink_metadata(path).map_err(|_| PreparationError::InvalidInput {
        path: relative.to_owned(),
    })?;
    check_liveness_deadline(deadline)?;
    if after_path.file_type().is_symlink()
        || !same_regular_file_version(&opened, &after_open)
        || !same_regular_file_version(&opened, &after_path)
    {
        return Err(PreparationError::InvalidInput {
            path: relative.to_owned(),
        });
    }
    check_liveness_deadline(deadline)?;
    Ok((length, digest.finalize().into()))
}

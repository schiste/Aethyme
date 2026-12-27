//! Where the broker keeps its run state.

use super::*;

pub(in super::super) const ARTIFACT_SWEEP_WORKER_LOCK_RELPATH: &str =
    ".aethyme/run/gc-artifact-worker.lock";

/// Create the dedicated broker runtime directory and prove it remains inside
/// the repository before opening the worker's advisory singleton lock.
/// This repository's `.aethyme/run`, created when missing, refused when it
/// or `.aethyme` is not a real directory or resolves outside the repository.
pub(in super::super) fn real_broker_run_dir(main_root: &Path) -> Result<PathBuf, BrokerOpError> {
    let root = std::fs::canonicalize(main_root).map_err(|source| crate::BrokerError::Io {
        path: main_root.to_path_buf(),
        source,
    })?;
    let state_dir = root.join(".aethyme");
    let state_metadata =
        std::fs::symlink_metadata(&state_dir).map_err(|source| crate::BrokerError::Io {
            path: state_dir.clone(),
            source,
        })?;
    if !state_metadata.file_type().is_dir() {
        return Err(worker_path_error(
            &state_dir,
            "repository state path is not a real directory",
        ));
    }

    let run_dir = state_dir.join("run");
    match std::fs::symlink_metadata(&run_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(worker_path_error(
                &run_dir,
                "broker runtime path is not a real directory",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::create_dir(&run_dir) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(crate::BrokerError::Io {
                        path: run_dir.clone(),
                        source,
                    }
                    .into());
                }
            }
            let metadata =
                std::fs::symlink_metadata(&run_dir).map_err(|source| crate::BrokerError::Io {
                    path: run_dir.clone(),
                    source,
                })?;
            if !metadata.file_type().is_dir() {
                return Err(worker_path_error(
                    &run_dir,
                    "broker runtime path is not a real directory",
                ));
            }
        }
        Err(source) => {
            return Err(crate::BrokerError::Io {
                path: run_dir.clone(),
                source,
            }
            .into());
        }
    }
    let canonical_run =
        std::fs::canonicalize(&run_dir).map_err(|source| crate::BrokerError::Io {
            path: run_dir.clone(),
            source,
        })?;
    if !canonical_run.starts_with(&root) {
        return Err(worker_path_error(
            &run_dir,
            "broker runtime path resolves outside the repository",
        ));
    }
    Ok(canonical_run)
}

pub(in super::super) fn artifact_sweep_worker_lock_path(
    main_root: &Path,
) -> Result<PathBuf, BrokerOpError> {
    let canonical_run = real_broker_run_dir(main_root)?;
    let lock_path = canonical_run.join("gc-artifact-worker.lock");
    match std::fs::symlink_metadata(&lock_path) {
        Ok(metadata) if metadata.file_type().is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() != 1 {
                    return Err(worker_path_error(
                        &lock_path,
                        "worker lock file must not have hard links",
                    ));
                }
            }
        }
        Ok(_) => {
            return Err(worker_path_error(
                &lock_path,
                "worker lock path is not a regular file",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(crate::BrokerError::Io {
                path: lock_path,
                source,
            }
            .into());
        }
    }
    Ok(lock_path)
}

pub(in super::super) fn worker_path_error(path: &Path, message: &str) -> BrokerOpError {
    crate::BrokerError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_string()),
    }
    .into()
}

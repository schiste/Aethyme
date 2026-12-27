//! Lock paths and files of a repository.

use super::*;

/// The writer-preference lock in front of a shareable lane `key`.
pub(super) fn wide_intent_key(key: &str) -> String {
    format!("{key}::wide-intent")
}

pub(super) fn repository_write_lock_path(main_root: &Path, repository: &str) -> PathBuf {
    main_root
        .join(".aethyme/locks/operations")
        .join(format!("{:016x}.lock", stable_hash(repository.as_bytes())))
}

pub(super) fn open_repository_write_lock_file(
    main_root: &Path,
    path: &Path,
) -> Result<File, BrokerOpError> {
    let dir = main_root.join(".aethyme/locks/operations");
    std::fs::create_dir_all(&dir)
        .map_err(|source| BrokerOpError::OperationIo { path: dir, source })?;
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|source| BrokerOpError::OperationIo {
            path: path.to_path_buf(),
            source,
        })
}

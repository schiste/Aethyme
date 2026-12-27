//! Per-file fragments on disk.

use std::io;
use std::path::{Path, PathBuf};

use super::atomic::{atomic_write, read_file};
use crate::binary::{
    FragmentDecodeError, FragmentEncodeError, read_fragment_bytes, write_fragment_bytes,
};
use crate::fragment::Fragment;
use crate::layout::{InvalidPath, fragment_path, validate_source_path};

/// Write a Fragment to its canonical location under `<repo>/.aethyme/
/// graph/<source_path>.bin`. Creates parent directories as needed.
/// Uses atomic-rename to make the file appear atomically.
pub fn write_fragment(
    repo_root: &Path,
    source_path: &str,
    fragment: &Fragment,
) -> Result<PathBuf, FragmentWriteError> {
    validate_source_path(source_path).map_err(FragmentWriteError::Path)?;
    let bytes = write_fragment_bytes(fragment).map_err(FragmentWriteError::Encode)?;
    let target = fragment_path(repo_root, source_path);
    atomic_write(repo_root, &target, &bytes).map_err(FragmentWriteError::Io)?;
    Ok(target)
}

/// Read a Fragment from its canonical location.
pub fn read_fragment(repo_root: &Path, source_path: &str) -> Result<Fragment, FragmentReadError> {
    validate_source_path(source_path).map_err(FragmentReadError::Path)?;
    let target = fragment_path(repo_root, source_path);
    let bytes = read_file(&target).map_err(FragmentReadError::Io)?;
    read_fragment_bytes(&bytes).map_err(FragmentReadError::Decode)
}

#[derive(Debug)]
pub enum FragmentWriteError {
    Path(InvalidPath),
    Encode(FragmentEncodeError),
    Io(io::Error),
}

impl std::fmt::Display for FragmentWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "fragment write: {e}"),
            Self::Encode(e) => write!(f, "fragment write: {e}"),
            Self::Io(e) => write!(f, "fragment write I/O: {e}"),
        }
    }
}

impl std::error::Error for FragmentWriteError {}

#[derive(Debug)]
pub enum FragmentReadError {
    Path(InvalidPath),
    Decode(FragmentDecodeError),
    Io(io::Error),
}

impl std::fmt::Display for FragmentReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "fragment read: {e}"),
            Self::Decode(e) => write!(f, "fragment read: {e}"),
            Self::Io(e) => write!(f, "fragment read I/O: {e}"),
        }
    }
}

impl std::error::Error for FragmentReadError {}

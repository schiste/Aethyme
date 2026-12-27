//! Per-module index shards on disk.

use std::io;
use std::path::{Path, PathBuf};

use super::atomic::{atomic_write, read_file};
use crate::index_shard::{
    IndexShardDecodeError, IndexShardEncodeError, SymbolRecord, read_index_shard_bytes,
    write_index_shard_bytes,
};
use crate::layout::{InvalidPath, index_shard_path, validate_module_name};

/// Write an index shard to its canonical location under `<repo>/
/// .aethyme/graph/_index/<module>.ndjson`. Creates parent
/// directories as needed; atomic-renames into place.
pub fn write_index_shard(
    repo_root: &Path,
    module: &str,
    records: &[SymbolRecord],
) -> Result<PathBuf, IndexShardWriteError> {
    validate_module_name(module).map_err(IndexShardWriteError::Path)?;
    let bytes = write_index_shard_bytes(records).map_err(IndexShardWriteError::Encode)?;
    let target = index_shard_path(repo_root, module);
    atomic_write(repo_root, &target, &bytes).map_err(IndexShardWriteError::Io)?;
    Ok(target)
}

/// Read an index shard from its canonical location.
pub fn read_index_shard(
    repo_root: &Path,
    module: &str,
) -> Result<Vec<SymbolRecord>, IndexShardReadError> {
    validate_module_name(module).map_err(IndexShardReadError::Path)?;
    let target = index_shard_path(repo_root, module);
    let bytes = read_file(&target).map_err(IndexShardReadError::Io)?;
    read_index_shard_bytes(&bytes).map_err(IndexShardReadError::Decode)
}

#[derive(Debug)]
pub enum IndexShardWriteError {
    Path(InvalidPath),
    Encode(IndexShardEncodeError),
    Io(io::Error),
}

impl std::fmt::Display for IndexShardWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "index shard write: {e}"),
            Self::Encode(e) => write!(f, "index shard write: {e}"),
            Self::Io(e) => write!(f, "index shard write I/O: {e}"),
        }
    }
}

impl std::error::Error for IndexShardWriteError {}

#[derive(Debug)]
pub enum IndexShardReadError {
    Path(InvalidPath),
    Decode(IndexShardDecodeError),
    Io(io::Error),
}

impl std::fmt::Display for IndexShardReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "index shard read: {e}"),
            Self::Decode(e) => write!(f, "index shard read: {e}"),
            Self::Io(e) => write!(f, "index shard read I/O: {e}"),
        }
    }
}

impl std::error::Error for IndexShardReadError {}

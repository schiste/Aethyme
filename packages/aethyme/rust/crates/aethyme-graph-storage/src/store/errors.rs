//! Why the store cannot be opened or queried.

use std::path::PathBuf;

use crate::disk::{FragmentReadError, IndexShardReadError};

#[derive(Debug)]
pub enum StoreOpenError {
    MissingLayout { expected: PathBuf },
    Io { path: PathBuf, message: String },
}

impl std::fmt::Display for StoreOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLayout { expected } => write!(
                f,
                "FragmentStore: expected graph directory at {expected:?} \
                 (repo bootstrapped? run `aethyme-graph-index` first)"
            ),
            Self::Io { path, message } => {
                write!(f, "FragmentStore: I/O at {path:?}: {message}")
            }
        }
    }
}

impl std::error::Error for StoreOpenError {}

#[derive(Debug)]
pub enum StoreLookupError {
    Open(StoreOpenError),
    Fragment(FragmentReadError),
    Read(IndexShardReadError),
}

impl std::fmt::Display for StoreLookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(e) => write!(f, "store lookup: {e}"),
            Self::Fragment(e) => write!(f, "store lookup: {e}"),
            Self::Read(e) => write!(f, "store lookup: {e}"),
        }
    }
}

impl std::error::Error for StoreLookupError {}

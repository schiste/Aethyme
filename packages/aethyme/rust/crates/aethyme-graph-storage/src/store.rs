//! `FragmentStore`: a read-side wrapper around a repo's
//! `.aethyme/graph/` directory.
//!
//! Phase 4.3 — provides the query surface that downstream
//! consumers (the engine, the query CLI, future code-nav tooling)
//! call to look up symbols and walk the graph without each one
//! having to re-derive paths from the layout helpers.
//!
//! Read-only. Writes still go through the per-call helpers in
//! `disk.rs` (`write_fragment`, `write_index_shard`).

mod census;
mod dirs;
mod errors;
mod listing;
mod overlays;
mod search;
mod walk;

use std::path::{Path, PathBuf};

pub use errors::{StoreLookupError, StoreOpenError};

use crate::disk::{FragmentReadError, IndexShardReadError, read_fragment, read_index_shard};
use crate::fragment::Fragment;
use crate::index_shard::SymbolRecord;
use crate::layout::{AETHYME_DIR, GRAPH_SUBDIR};

/// A read-only view of a repo's committed Aethyme graph.
///
/// Construction does NOT preload anything — it just records the
/// repo root and validates the layout exists. Per-query reads
/// happen lazily and aren't cached at this layer (a future
/// caching wrapper can sit on top if needed; tests will tell us
/// when that becomes worthwhile).
#[derive(Debug, Clone)]
pub struct FragmentStore {
    repo_root: PathBuf,
}

impl FragmentStore {
    /// Open the store at the given repo root. Verifies the
    /// `.aethyme/graph/` directory exists; returns
    /// [`StoreOpenError::MissingLayout`] if not (typical cause:
    /// the repo hasn't been bootstrapped via `bootstrap_repo`).
    pub fn open(repo_root: impl Into<PathBuf>) -> Result<Self, StoreOpenError> {
        let repo_root = repo_root.into();
        let graph_dir = repo_root.join(AETHYME_DIR).join(GRAPH_SUBDIR);
        if !graph_dir.is_dir() {
            return Err(StoreOpenError::MissingLayout {
                expected: graph_dir,
            });
        }
        Ok(FragmentStore { repo_root })
    }

    /// The repo root this store reads from.
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// Read the fragment for the given source path.
    pub fn read_fragment(&self, source_path: &str) -> Result<Fragment, FragmentReadError> {
        read_fragment(&self.repo_root, source_path)
    }

    /// Read the per-module index shard for the given module.
    pub fn read_index_shard(&self, module: &str) -> Result<Vec<SymbolRecord>, IndexShardReadError> {
        read_index_shard(&self.repo_root, module)
    }
}

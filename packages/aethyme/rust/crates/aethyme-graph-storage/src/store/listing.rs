//! What is on disk: indexed sources, modules and overlay kinds.

use super::walk::collect_bin_files;
use super::{FragmentStore, StoreOpenError};
use crate::layout::{FRAGMENT_EXT, INDEX_SHARD_EXT};

impl FragmentStore {
    /// Enumerate every source path that has a fragment on disk.
    ///
    /// Walks `<repo>/.aethyme/graph/` and returns the relative
    /// source paths (with the `.bin` extension stripped). Sorted
    /// for deterministic iteration.
    pub fn list_indexed_source_paths(&self) -> Result<Vec<String>, StoreOpenError> {
        let graph_dir = self.graph_dir();
        let mut paths = Vec::new();
        collect_bin_files(&graph_dir, &graph_dir, &mut paths).map_err(|e| StoreOpenError::Io {
            path: graph_dir.clone(),
            message: e.to_string(),
        })?;
        paths.sort();
        Ok(paths)
    }

    /// Enumerate every module that has an index shard on disk.
    pub fn list_modules(&self) -> Result<Vec<String>, StoreOpenError> {
        let index_dir = self.index_dir();
        if !index_dir.is_dir() {
            // No shards yet — empty result rather than an error.
            return Ok(Vec::new());
        }
        let mut modules = Vec::new();
        let entries = std::fs::read_dir(&index_dir).map_err(|e| StoreOpenError::Io {
            path: index_dir.clone(),
            message: e.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| StoreOpenError::Io {
                path: index_dir.clone(),
                message: e.to_string(),
            })?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(module) = name.strip_suffix(&format!(".{INDEX_SHARD_EXT}")) {
                modules.push(module.to_string());
            }
        }
        modules.sort();
        Ok(modules)
    }

    /// Enumerate every overlay kind that has a file on disk.
    /// Returns kinds with the `.bin` extension stripped, sorted.
    pub fn list_overlays(&self) -> Result<Vec<String>, StoreOpenError> {
        let overlays_dir = self.overlays_dir();
        if !overlays_dir.is_dir() {
            // No overlays yet — empty result rather than an error.
            return Ok(Vec::new());
        }
        let mut kinds = Vec::new();
        let entries = std::fs::read_dir(&overlays_dir).map_err(|e| StoreOpenError::Io {
            path: overlays_dir.clone(),
            message: e.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| StoreOpenError::Io {
                path: overlays_dir.clone(),
                message: e.to_string(),
            })?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(kind) = name.strip_suffix(&format!(".{FRAGMENT_EXT}")) {
                kinds.push(kind.to_string());
            }
        }
        kinds.sort();
        Ok(kinds)
    }
}

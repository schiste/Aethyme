//! The public query API of `GraphStore` and `ReadOnlyGraphStore`.

use super::*;

mod anchors;
mod areas;
mod chains;
mod coverage;
mod display;
mod edges;
mod hierarchy;
mod lookup;
mod neighbors;
mod overviews;
mod paths;
mod relations;
mod risks;
mod subsystems;
mod surfaces;
mod symbols;
mod tasks;
mod under_path;

impl ReadOnlyGraphStore {
    /// Read previously-written repo metadata, if any.
    pub fn repo_metadata(&self) -> Result<Option<RepoMetadata>, GraphStoreError> {
        repo_metadata_from(&self.db)
    }
}

//! Repository-level provenance for committed graph fragments.
//!
//! The manifest binds generated graph bytes to the exact committed tree while
//! excluding the graph outputs themselves. Consumers can therefore validate
//! freshness from Git metadata and committed fragment bytes without parsing
//! repository source or regenerating the graph.

use std::path::Path;

use serde::{Deserialize, Serialize};

mod digest;
mod error;
mod mode;
use digest::filesystem_fragment_set_digest;
pub use digest::{committed_source_tree_digest, graph_fragment_set_digest};
pub use error::GraphManifestError;

#[cfg(test)]
mod tests;

pub const GRAPH_MANIFEST_RELPATH: &str = ".aethyme/graph/manifest.json";
pub const GRAPH_MANIFEST_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphAuthorityManifest {
    pub schema_version: u32,
    pub repository: String,
    pub engine_version: String,
    pub source_tree_sha256: String,
    pub fragment_set_sha256: String,
}

impl GraphAuthorityManifest {
    pub fn build(
        repo_root: &Path,
        revision: &str,
        repository: &str,
        engine_version: &str,
    ) -> Result<Self, GraphManifestError> {
        Ok(Self {
            schema_version: GRAPH_MANIFEST_SCHEMA_VERSION,
            repository: repository.to_string(),
            engine_version: engine_version.to_string(),
            source_tree_sha256: committed_source_tree_digest(repo_root, revision)?,
            fragment_set_sha256: filesystem_fragment_set_digest(repo_root)?,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, GraphManifestError> {
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| GraphManifestError::Encode(error.to_string()))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, GraphManifestError> {
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|error| GraphManifestError::Decode(error.to_string()))?;
        if manifest.schema_version != GRAPH_MANIFEST_SCHEMA_VERSION {
            return Err(GraphManifestError::UnsupportedSchema(
                manifest.schema_version,
            ));
        }
        Ok(manifest)
    }
}

pub fn write_graph_authority_manifest(
    repo_root: &Path,
    revision: &str,
    repository: &str,
    engine_version: &str,
) -> Result<GraphAuthorityManifest, GraphManifestError> {
    crate::ensure_isolated_graph_write(repo_root).map_err(|source| GraphManifestError::Io {
        path: repo_root.to_path_buf(),
        source,
    })?;
    let manifest = GraphAuthorityManifest::build(repo_root, revision, repository, engine_version)?;
    let path = repo_root.join(GRAPH_MANIFEST_RELPATH);
    crate::disk::atomic_write(repo_root, &path, &manifest.encode()?)
        .map_err(|source| GraphManifestError::Io { path, source })?;
    Ok(manifest)
}

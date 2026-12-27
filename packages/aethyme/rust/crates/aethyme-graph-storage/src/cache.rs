//! Immutable, content-addressed cache for derived graph-store artifacts.
//!
//! Entries are opaque files. Callers open only a private copy, validate its
//! storage schema, and rebind worktree-local metadata before publication.

use std::fs::File;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

mod digest;
mod durability;
mod entry;
mod environment;
mod files;
mod locking;
use digest::sha256_bytes;

#[cfg(test)]
mod tests;

pub const GRAPH_STORE_CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphStoreCacheKey {
    pub source_tree_sha256: String,
    pub fragment_manifest_sha256: String,
    pub engine_version: String,
    pub engine_protocol_version: u32,
    pub storage_schema_version: u32,
}

impl GraphStoreCacheKey {
    pub fn digest(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        Ok(sha256_bytes(&bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedGraphStoreArtifact {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CacheMetadata {
    schema_version: u32,
    key: GraphStoreCacheKey,
    key_sha256: String,
    artifact_sha256: String,
    artifact_bytes: u64,
}

pub struct GraphStoreArtifactCache {
    root: PathBuf,
}

pub struct GraphStoreCacheEntry {
    _lock: File,
    directory: PathBuf,
    key: GraphStoreCacheKey,
    key_sha256: String,
}

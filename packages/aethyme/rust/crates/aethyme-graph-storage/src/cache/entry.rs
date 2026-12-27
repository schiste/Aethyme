//! Verified reads and staged publication of one locked entry.

use std::path::Path;

use super::digest::sha256_file;
use super::durability::sync_parent;
use super::files::{copy_new, read_regular_bounded, replace_regular, write_new};
use super::{
    CacheMetadata, CachedGraphStoreArtifact, GRAPH_STORE_CACHE_SCHEMA_VERSION, GraphStoreCacheEntry,
};

impl GraphStoreCacheEntry {
    pub fn key_sha256(&self) -> &str {
        &self.key_sha256
    }

    pub fn lookup(&self) -> Result<Option<CachedGraphStoreArtifact>, String> {
        let metadata_path = self.directory.join("metadata.json");
        let artifact_path = self.directory.join("graph_store.redb");
        let metadata_bytes = match read_regular_bounded(&metadata_path, 64 * 1024)? {
            Some(bytes) => bytes,
            None => return Ok(None),
        };
        let metadata = match serde_json::from_slice::<CacheMetadata>(&metadata_bytes) {
            Ok(metadata) => metadata,
            Err(_) => return Ok(None),
        };
        if metadata.schema_version != GRAPH_STORE_CACHE_SCHEMA_VERSION
            || metadata.key != self.key
            || metadata.key_sha256 != self.key_sha256
        {
            return Ok(None);
        }
        let artifact_metadata = match std::fs::symlink_metadata(&artifact_path) {
            Ok(metadata) if metadata.file_type().is_file() => metadata,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("inspect cached graph store: {error}")),
        };
        if artifact_metadata.len() != metadata.artifact_bytes {
            return Ok(None);
        }
        let artifact_sha256 = sha256_file(&artifact_path)?;
        if artifact_sha256 != metadata.artifact_sha256 {
            return Ok(None);
        }
        Ok(Some(CachedGraphStoreArtifact {
            path: artifact_path,
            bytes: metadata.artifact_bytes,
            sha256: artifact_sha256,
        }))
    }

    pub fn store(&self, source: &Path) -> Result<CachedGraphStoreArtifact, String> {
        let source_metadata = std::fs::symlink_metadata(source)
            .map_err(|error| format!("inspect graph store for caching: {error}"))?;
        if !source_metadata.file_type().is_file() {
            return Err("graph store cache source is not a regular file".into());
        }
        let suffix = format!("{}.{}", std::process::id(), now_nanos());
        let artifact_temp = self.directory.join(format!("artifact.{suffix}.tmp"));
        let metadata_temp = self.directory.join(format!("metadata.{suffix}.tmp"));
        let artifact_path = self.directory.join("graph_store.redb");
        let metadata_path = self.directory.join("metadata.json");

        copy_new(source, &artifact_temp)?;
        let artifact_sha256 = sha256_file(&artifact_temp)?;
        let artifact_bytes = std::fs::metadata(&artifact_temp)
            .map_err(|error| format!("inspect staged cached graph store: {error}"))?
            .len();
        let metadata = CacheMetadata {
            schema_version: GRAPH_STORE_CACHE_SCHEMA_VERSION,
            key: self.key.clone(),
            key_sha256: self.key_sha256.clone(),
            artifact_sha256: artifact_sha256.clone(),
            artifact_bytes,
        };
        let metadata_bytes = serde_json::to_vec_pretty(&metadata).map_err(|e| e.to_string())?;
        write_new(&metadata_temp, &metadata_bytes)?;
        replace_regular(&artifact_temp, &artifact_path)?;
        replace_regular(&metadata_temp, &metadata_path)?;
        sync_parent(&metadata_path)?;
        Ok(CachedGraphStoreArtifact {
            path: artifact_path,
            bytes: artifact_bytes,
            sha256: artifact_sha256,
        })
    }
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

//! Bounded, cached reads of trees and blobs.

use super::*;

impl Reader<'_> {
    pub(super) fn entries(&mut self, id: &SourceSnapshotId) -> Result<Entries, ComposeError> {
        if let Some(entries) = self.manifests.get(id) {
            return Ok(entries.clone());
        }
        let bytes = collaboration_archive::read_object(self.store, &ObjectDigest::of_snapshot(id))?;
        self.bytes += bytes.len() as u64;
        let snapshot = collaboration_archive::parse_manifest(&bytes)
            .filter(|snapshot| snapshot.id() == *id)
            .ok_or_else(|| ArchiveError::CorruptObject {
                digest: ObjectDigest::of_snapshot(id).hex(),
            })?;
        let entries: Entries = snapshot
            .entries()
            .iter()
            .map(|entry| {
                (
                    entry.path().to_vec(),
                    (entry.kind(), *entry.content_sha256()),
                )
            })
            .collect();
        self.manifests.insert(id.clone(), entries.clone());
        Ok(entries)
    }

    pub(super) fn blob(&mut self, digest: &[u8; 32]) -> Result<Vec<u8>, ComposeError> {
        if let Some(bytes) = self.cache.get(digest) {
            return Ok(bytes.clone());
        }
        let bytes =
            collaboration_archive::read_object(self.store, &ObjectDigest::from_bytes(*digest))?;
        if self.charged.insert(*digest) {
            self.bytes += bytes.len() as u64;
        }
        self.remember(*digest, &bytes);
        Ok(bytes)
    }

    pub(super) fn remember(&mut self, digest: [u8; 32], bytes: &[u8]) {
        let size = bytes.len() as u64;
        if size > CACHE_LIMIT {
            return;
        }
        if self.cached_bytes + size > CACHE_LIMIT {
            self.cache.clear();
            self.cached_bytes = 0;
        }
        self.cached_bytes += size;
        self.cache.insert(digest, bytes.to_vec());
    }

    /// Count a blob the candidate will hold, by its stored size, without
    /// reading it.
    pub(super) fn charge(&mut self, digest: &[u8; 32]) -> Result<(), ComposeError> {
        if !self.charged.insert(*digest) {
            return Ok(());
        }
        let path =
            collaboration_archive::object_path(self.store, &ObjectDigest::from_bytes(*digest));
        let size = std::fs::metadata(&path)
            .map_err(|source| match source.kind() {
                std::io::ErrorKind::NotFound => {
                    ComposeError::Archive(ArchiveError::MissingObject {
                        digest: ObjectDigest::from_bytes(*digest).hex(),
                    })
                }
                _ => io(&path, source),
            })?
            .len();
        self.bytes += size;
        Ok(())
    }
}

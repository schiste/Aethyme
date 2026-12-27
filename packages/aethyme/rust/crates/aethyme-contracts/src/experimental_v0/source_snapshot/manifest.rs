//! The canonical snapshot, its manifest and identity.

use super::*;

impl SourceSnapshot {
    /// Validate and canonically order `entries`. Input order does not matter;
    /// the first rule an entry breaks is reported.
    pub fn new(
        entries: impl IntoIterator<Item = SourceEntry>,
    ) -> Result<Self, SourceSnapshotError> {
        let mut entries: Vec<SourceEntry> = entries.into_iter().collect();
        for entry in &entries {
            validate_path(&entry.path)?;
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        for pair in entries.windows(2) {
            if pair[0].path == pair[1].path {
                return Err(SourceSnapshotError::DuplicatePath {
                    path: pair[0].path.clone(),
                });
            }
        }
        check_file_directory_conflicts(&entries)?;
        Ok(Self { entries })
    }

    /// Entries in canonical order.
    pub fn entries(&self) -> &[SourceEntry] {
        &self.entries
    }

    /// The exact bytes the ID hashes. Exposed so another implementation can
    /// compare its manifest byte for byte, not just its final digest.
    pub fn manifest_bytes(&self) -> Vec<u8> {
        let mut manifest = MANIFEST_HEADER.to_vec();
        for entry in &self.entries {
            manifest.extend_from_slice(entry.kind.git_mode().as_bytes());
            manifest.push(b' ');
            manifest.extend_from_slice(HEXLOWER.encode(&entry.content_sha256).as_bytes());
            manifest.push(b' ');
            manifest.extend_from_slice(&entry.path);
            manifest.push(0);
        }
        manifest
    }

    pub fn id(&self) -> SourceSnapshotId {
        SourceSnapshotId(digest::encode(&self.manifest_bytes()))
    }
}

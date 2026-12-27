//! Reading the FileId map of one snapshot.

use super::*;

impl ProjectFileIdentityState {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn snapshot(&self) -> &SourceSnapshotId {
        &self.snapshot
    }

    pub fn files(&self) -> impl Iterator<Item = &FileState> {
        self.files.values()
    }

    pub fn file_id(&self, path: &[u8]) -> Option<&FileId> {
        self.files.get(path).map(|file| &file.file_id)
    }
}

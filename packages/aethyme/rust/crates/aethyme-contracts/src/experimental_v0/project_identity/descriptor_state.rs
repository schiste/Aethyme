//! The source and identity state a descriptor establishes.

use super::*;

impl ProjectDescriptor {
    pub fn file_map(&self) -> BTreeMap<Vec<u8>, FileId> {
        self.files
            .iter()
            .map(|file| (file.path.clone(), file.file_id.clone()))
            .collect()
    }

    /// Build the opaque initial identity state for this exact enrollment.
    /// This mapping value is not proof that the descriptor was approved or
    /// associated with another clone; the broker must validate the committed
    /// binding before using it as established local history.
    pub fn initial_file_identity_state(
        &self,
    ) -> Result<ProjectFileIdentityState, ProjectIdentityError> {
        self.validate()?;
        let files = self
            .files
            .iter()
            .map(|file| {
                (
                    file.path.clone(),
                    FileState {
                        path: file.path.clone(),
                        kind: file.kind,
                        content_sha256: file.content_sha256,
                        file_id: file.file_id.clone(),
                    },
                )
            })
            .collect();
        Ok(ProjectFileIdentityState {
            project_id: self.project_id.clone(),
            snapshot: self.anchor_snapshot.clone(),
            files,
        })
    }

    pub fn anchor_source(&self) -> Result<SourceSnapshot, ProjectIdentityError> {
        SourceSnapshot::new(self.files.iter().map(|file| {
            SourceEntry::from_content_digest(file.path.clone(), file.kind, file.content_sha256)
        }))
        .map_err(ProjectIdentityError::Snapshot)
    }
}

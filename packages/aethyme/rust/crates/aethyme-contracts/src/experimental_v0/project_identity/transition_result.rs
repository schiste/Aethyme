//! What a transition produces.

use super::*;

impl FileIdentityTransition {
    pub fn result_files(&self) -> &[FileState] {
        &self.result_files
    }

    pub fn changes(&self) -> &[FileChange] {
        &self.changes
    }

    pub fn result_identity_state(&self) -> ProjectFileIdentityState {
        ProjectFileIdentityState {
            project_id: self.project_id.clone(),
            snapshot: self.result.clone(),
            files: self
                .result_files
                .iter()
                .cloned()
                .map(|file| (file.path.clone(), file))
                .collect(),
        }
    }
}

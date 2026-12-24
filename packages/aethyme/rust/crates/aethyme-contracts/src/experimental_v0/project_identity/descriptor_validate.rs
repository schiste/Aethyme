//! The invariants of a descriptor and its anchor.

use super::*;

impl ProjectDescriptor {
    pub fn validate(&self) -> Result<(), ProjectIdentityError> {
        validate_commit(&self.anchor_commit)?;
        if self.files.len() > MAX_DESCRIPTOR_FILES {
            return Err(ProjectIdentityError::TooManyFiles {
                count: self.files.len(),
            });
        }
        let encoded_bytes = self.canonical_bytes().len();
        if encoded_bytes > MAX_DESCRIPTOR_BYTES {
            return Err(ProjectIdentityError::DescriptorTooLarge {
                bytes: encoded_bytes,
            });
        }
        let source = self.anchor_source()?;
        if source.id() != self.anchor_snapshot {
            return Err(ProjectIdentityError::AnchorSnapshotMismatch {
                expected: self.anchor_snapshot.to_string(),
                actual: source.id().to_string(),
            });
        }
        let mut ids = BTreeSet::new();
        for file in &self.files {
            if file.file_id != FileId::enrolled(&self.project_id, &self.anchor_snapshot, &file.path)
            {
                return Err(ProjectIdentityError::InvalidFileEntry(
                    "enrollment FileId does not match project, snapshot, and raw path bytes".into(),
                ));
            }
            if !ids.insert(file.file_id.clone()) {
                return Err(ProjectIdentityError::DuplicateFileId(
                    file.file_id.to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn validate_anchor(
        &self,
        commit: &str,
        snapshot: &SourceSnapshot,
    ) -> Result<(), ProjectIdentityError> {
        if self.anchor_commit != commit {
            return Err(ProjectIdentityError::AnchorCommitMismatch {
                expected: self.anchor_commit.clone(),
                actual: commit.to_string(),
            });
        }
        if self.anchor_snapshot != snapshot.id() || self.anchor_source()? != *snapshot {
            return Err(ProjectIdentityError::AnchorSnapshotMismatch {
                expected: self.anchor_snapshot.to_string(),
                actual: snapshot.id().to_string(),
            });
        }
        Ok(())
    }
}

pub(super) fn validate_commit(value: &str) -> Result<(), ProjectIdentityError> {
    if (value.len() == 40 || value.len() == 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(ProjectIdentityError::InvalidCommit(value.to_string()))
    }
}

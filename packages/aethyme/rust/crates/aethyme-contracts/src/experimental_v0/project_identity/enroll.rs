//! Enrolling a source snapshot into a descriptor.

use super::*;

impl ProjectDescriptor {
    pub fn from_snapshot(
        project_id: ProjectId,
        anchor_commit: impl AsRef<str>,
        snapshot: &SourceSnapshot,
    ) -> Result<Self, ProjectIdentityError> {
        let anchor_commit = anchor_commit.as_ref();
        validate_commit(anchor_commit)?;
        let anchor_commit = anchor_commit.to_string();
        if snapshot.entries().len() > MAX_DESCRIPTOR_FILES {
            return Err(ProjectIdentityError::TooManyFiles {
                count: snapshot.entries().len(),
            });
        }
        let anchor_snapshot = snapshot.id();
        let empty_descriptor = descriptor_value(
            &project_id,
            &anchor_commit,
            &anchor_snapshot,
            Value::Array(Vec::new()),
        );
        let mut encoded_size =
            canonical_json::bounded_canonical_size(&empty_descriptor, MAX_DESCRIPTOR_BYTES).ok_or(
                ProjectIdentityError::DescriptorTooLarge {
                    bytes: MAX_DESCRIPTOR_BYTES + 1,
                },
            )?;
        let mut files = Vec::with_capacity(snapshot.entries().len());
        for entry in snapshot.entries() {
            let file_id = FileId::enrolled(&project_id, &anchor_snapshot, entry.path());
            // Measure one bounded entry before retaining its path bytes or
            // constructing the next path-hex Value.
            let encoded_file =
                descriptor_file_value(entry.path(), entry.kind(), entry.content_sha256(), &file_id);
            let file_size =
                canonical_json::bounded_canonical_size(&encoded_file, MAX_DESCRIPTOR_BYTES).ok_or(
                    ProjectIdentityError::DescriptorTooLarge {
                        bytes: MAX_DESCRIPTOR_BYTES + 1,
                    },
                )?;
            let comma_size = if files.is_empty() { 0 } else { 1 };
            encoded_size = encoded_size
                .checked_add(file_size)
                .and_then(|size| size.checked_add(comma_size))
                .ok_or(ProjectIdentityError::DescriptorTooLarge {
                    bytes: MAX_DESCRIPTOR_BYTES + 1,
                })?;
            if encoded_size > MAX_DESCRIPTOR_BYTES {
                return Err(ProjectIdentityError::DescriptorTooLarge {
                    bytes: encoded_size,
                });
            }
            files.push(EnrolledFile {
                path: entry.path().to_vec(),
                kind: entry.kind(),
                content_sha256: *entry.content_sha256(),
                file_id,
            });
        }
        let descriptor = Self {
            project_id,
            anchor_commit,
            anchor_snapshot,
            files,
        };
        descriptor.validate()?;
        Ok(descriptor)
    }
}

//! How enrollment and proposals derive a FileId.

use super::*;

impl FileId {
    pub(super) fn enrolled(project: &ProjectId, snapshot: &SourceSnapshotId, path: &[u8]) -> Self {
        let mut input = FILE_ID_DOMAIN.to_vec();
        input.extend_from_slice(project.as_str().as_bytes());
        input.push(0);
        input.extend_from_slice(snapshot.as_str().as_bytes());
        input.push(0);
        input.extend_from_slice(&(path.len() as u64).to_be_bytes());
        input.extend_from_slice(path);
        Self(format!("file:{}", digest::encode(&input)))
    }

    pub(super) fn proposed(
        project: &ProjectId,
        proposal: &str,
        result: &SourceSnapshotId,
        ordinal: u64,
        path: &[u8],
    ) -> Self {
        let mut input = PROPOSAL_FILE_ID_DOMAIN.to_vec();
        input.extend_from_slice(project.as_str().as_bytes());
        input.push(0);
        input.extend_from_slice(proposal.as_bytes());
        input.push(0);
        input.extend_from_slice(result.as_str().as_bytes());
        input.push(0);
        input.extend_from_slice(&ordinal.to_be_bytes());
        input.extend_from_slice(&(path.len() as u64).to_be_bytes());
        input.extend_from_slice(path);
        Self(format!("file:{}", digest::encode(&input)))
    }
}

//! Identifiers of native gate jobs.

use super::*;

pub(super) fn id(text: &str) -> Result<RecordId, NativeGateError> {
    RecordId::parse(text).map_err(|_| NativeGateError::Mismatch)
}

pub(super) fn commit(text: &str) -> Result<CommitOid, NativeGateError> {
    Ok(CommitOid::parse(text)?)
}

pub(super) fn snapshot(text: &str) -> Result<SourceSnapshotId, NativeGateError> {
    SourceSnapshotId::parse(text).map_err(|_| NativeGateError::Mismatch)
}

pub(super) fn digest(text: &str) -> Result<ObjectDigest, NativeGateError> {
    Ok(ObjectDigest::of_snapshot(&snapshot(&format!(
        "sha256:{text}"
    ))?))
}

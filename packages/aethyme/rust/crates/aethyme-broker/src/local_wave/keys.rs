//! Record identities used by wave records.

use super::*;

pub(super) fn id(value: &str) -> Result<RecordId, WaveError> {
    RecordId::parse(value).map_err(|e| WaveError::Invalid(e.to_string()))
}

pub(super) fn snapshot(value: &str) -> Result<SourceSnapshotId, WaveError> {
    SourceSnapshotId::parse(value).map_err(|e| WaveError::Invalid(e.to_string()))
}

pub(super) fn object(value: &str) -> Result<ObjectDigest, WaveError> {
    Ok(ObjectDigest::of_snapshot(&snapshot(&format!(
        "sha256:{value}"
    ))?))
}

pub(super) fn record_ref(
    id_text: Option<&str>,
    object_text: Option<&str>,
) -> Result<Option<resolution::RecordRef>, WaveError> {
    match (id_text, object_text) {
        (None, None) => Ok(None),
        (Some(id_text), Some(object_text)) => Ok(Some(resolution::RecordRef {
            id: id(id_text)?,
            object: object(object_text)?,
        })),
        _ => Err(WaveError::Invalid(
            "stored wave record reference pair".into(),
        )),
    }
}

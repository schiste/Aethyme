//! Time, the ingress lock and notice records.

use super::*;

pub(super) fn now_ms() -> Result<i64, NoticeError> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| NoticeError::Invalid(error.to_string()))?
            .as_millis(),
    )
    .map_err(|_| NoticeError::Invalid("clock overflow".into()))
}

pub(super) fn ingress_lock(store: &CollaborationStore) -> Result<ExclusiveFileLock, NoticeError> {
    let spool = store.project_dir().join("spool");
    crate::host_state::protect_host_state_path(&spool, true)?;
    let path = spool.join("capture-notice-ingress.lock");
    Ok(ExclusiveFileLock::acquire(open_lock_file(&path)?)?)
}

pub(super) fn record(body: &NoticeBody) -> Result<Record, NoticeError> {
    Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":NOTICE_SCHEMA.name,"notice":body}))?,
        &[&NOTICE_SCHEMA],
    )
    .map_err(|error| NoticeError::Invalid(error.to_string()))
}

pub(super) fn decode_notice(id: &str, bytes: &[u8]) -> Result<(RecordId, NoticeBody), NoticeError> {
    let expected = RecordId::parse(id).map_err(|error| NoticeError::Invalid(error.to_string()))?;
    let record = Record::decode(bytes, &[&NOTICE_SCHEMA])
        .map_err(|error| NoticeError::Invalid(error.to_string()))?;
    if record.id() != expected || record.canonical_bytes() != bytes {
        return Err(NoticeError::Invalid("notice record digest".into()));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    let body: NoticeBody = serde_json::from_value(value["notice"].clone())?;
    Ok((expected, body))
}

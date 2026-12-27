//! Refusals, canonical encoding, ids and time.

use super::*;

pub(super) fn invalid(message: &str) -> AcceptanceError {
    AcceptanceError::Invalid(message.into())
}

pub(super) fn canonical<T: Serialize>(
    schema: &'static RecordSchema,
    value: &T,
) -> Result<Record, AcceptanceError> {
    Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":schema.name,"spec":value}))?,
        &[schema],
    )
    .map_err(|e| AcceptanceError::Invalid(e.to_string()))
}

pub(super) fn id(value: &str) -> Result<RecordId, AcceptanceError> {
    RecordId::parse(value).map_err(|_| invalid("record ID"))
}

pub(super) fn now() -> Result<i64, AcceptanceError> {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| invalid("clock"))?
            .as_millis(),
    )
    .map_err(|_| invalid("clock"))
}

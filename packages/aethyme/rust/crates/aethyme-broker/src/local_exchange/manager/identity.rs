//! The operator guard, the time and scope and stream ids.

use super::*;

pub(super) fn operator_guard(
    store: &mut CollaborationStore,
) -> Result<(Epoch, Guard), ExchangeError> {
    match authority::status(store) {
        Ok(witness) => {
            let guard = authority::guard(store, &witness.epoch)?;
            Ok((witness.epoch, guard))
        }
        Err(authority::AuthorityError::Io(error))
            if error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(authority::acquire(store)?)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn now() -> Result<i64, ExchangeError> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid("clock"))?
            .as_millis(),
    )
    .map_err(|_| invalid("clock"))
}

pub(in super::super) fn scope_id(spec: &PeerSpec) -> Result<RecordId, ExchangeError> {
    Ok(canonical(&SCOPE, &spec.scope)?.id())
}

pub(super) fn stream_id(stream: &StreamWitness) -> Result<RecordId, ExchangeError> {
    stream.validate()?;
    Ok(canonical(&STREAM, stream)?.id())
}

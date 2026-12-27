//! The ledger row of an attempt.

use super::*;

type AttemptStatusRow = (
    String,
    Option<i64>,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(super) fn attempt_status_conn(
    connection: &rusqlite::Connection,
    token: &str,
    session_label: &str,
) -> Result<ResolutionAttemptStatus, ResolutionError> {
    let row: Option<AttemptStatusRow> = connection
        .query_row(
            "SELECT coalesce(async_token,''), attempt_number, request_record_id,
                    coalesce(request_sha256,''), response_sha256, async_state,
                    outcome, detail, result_record_id, result_sha256,
                    session_label, client_key, decision_key, input_sha256,
                    input_manifest_sha256, dispatch_limits
             FROM resolution_attempts WHERE async_token=?1",
            [token],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                    row.get(13)?,
                    row.get(14)?,
                    row.get(15)?,
                ))
            },
        )
        .optional()?;
    let Some((
        stored_token,
        attempt,
        request_id,
        request_sha256,
        response_sha256,
        state,
        outcome,
        detail,
        result_id,
        result_sha256,
        stored_session,
        _client_key,
        _decision_key,
        input_sha256,
        input_manifest_sha256,
        dispatch_limits,
    )) = row
    else {
        return Err(invalid("unknown resolution attempt token"));
    };
    if stored_token != token || stored_session != session_label {
        return Err(invalid("resolution attempt provenance mismatch"));
    }
    let attempt = attempt
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| invalid("resolution attempt number is malformed"))?;
    let request_id = RecordId::parse(&request_id)
        .map_err(|_| invalid("resolution attempt request id is malformed"))?;
    let request_digest = parse_digest_hex(&request_sha256)?;
    let request = RecordRef {
        id: request_id,
        object: ObjectDigest::from_bytes(request_digest),
    };
    let result = match (result_id, result_sha256) {
        (Some(id), Some(digest)) => Some(RecordRef {
            id: RecordId::parse(&id).map_err(|_| invalid("result record id is malformed"))?,
            object: ObjectDigest::from_bytes(parse_digest_hex(&digest)?),
        }),
        (None, None) => None,
        _ => return Err(invalid("result record reference is incomplete")),
    };
    let input_sha256 = input_sha256
        .filter(|digest| !digest.is_empty())
        .ok_or_else(|| invalid("resolution attempt input digest is missing"))?;
    parse_digest_hex(&input_sha256)?;
    let input_manifest_sha256 = input_manifest_sha256
        .filter(|digest| !digest.is_empty())
        .ok_or_else(|| invalid("resolution attempt manifest digest is missing"))?;
    parse_digest_hex(&input_manifest_sha256)?;
    let limits = DispatchLimits::from_canonical_ledger_value(
        dispatch_limits
            .as_deref()
            .ok_or_else(|| invalid("resolution attempt dispatch limits are missing"))?,
    )?;
    Ok(ResolutionAttemptStatus {
        token: stored_token,
        session_label: stored_session,
        attempt,
        request,
        request_sha256,
        input_sha256,
        input_manifest_sha256,
        limits,
        response_sha256,
        state: ResolutionAttemptState::parse(&state)?,
        outcome,
        detail,
        result,
    })
}

pub(super) fn parse_digest_hex(text: &str) -> Result<[u8; 32], ResolutionError> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid("archive digest is malformed"));
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| invalid("archive digest is malformed"))?;
    }
    Ok(bytes)
}

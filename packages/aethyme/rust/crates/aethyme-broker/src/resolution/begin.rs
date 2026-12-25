//! Beginning an asynchronous attempt.

use super::*;

/// Begin one charged asynchronous attempt. `session_label` is provenance only;
/// current-wave eligibility and agent appointment must be proved by a future
/// controller caller. This API exports no live authority or dispatch, and it
/// cannot prevent a caller from sharing a separately known request beforehand.
/// A newly prepared payload is returned only after the charge and its retained
/// roots commit. Source inputs and audit evidence remain rooted indefinitely
/// in schema 27; a later explicit release/reconciliation lifecycle must prove
/// no late import is possible before those roots can be released. `client_key`
/// makes command retries idempotent.
pub fn begin_attempt(
    store: &mut CollaborationStore,
    repo: &Path,
    record: &RecordRef,
    session_label: &str,
    client_key: &str,
    limits: DispatchLimits,
) -> Result<BeginResolutionAttempt, ResolutionError> {
    validate_attempt_binding(session_label, "session label")?;
    validate_attempt_binding(client_key, "client key")?;
    let limits = limits.validate()?;
    let _archive = crate::collaboration_gc::archive_use(store)
        .map_err(|error| invalid(format!("archive retention: {error}")))?;
    let request = load_request_bounded(store, repo, record, request_record_limit(limits)?)?;
    let request_sha256 = record.object.hex();
    let input_sha256 = resolution_input_digest(&request, &record.object);
    let (manifest_bytes, input_manifest) = build_input_manifest(store, &request, limits)?;
    let encoded_limits = limits.canonical_ledger_value();
    let manifest_digest = collaboration_archive::put_object(store, &manifest_bytes)?;
    if manifest_digest.hex() != input_manifest.sha256 {
        return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
            digest: input_manifest.sha256,
        }));
    }

    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<ExistingAttemptRow> = transaction
        .query_row(
            "SELECT async_token, request_record_id, request_sha256, input_sha256,
                    input_manifest_sha256, dispatch_limits
             FROM resolution_attempts WHERE session_label=?1 AND client_key=?2",
            rusqlite::params![session_label, client_key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    if let Some((
        token,
        existing_request,
        existing_sha,
        existing_input_sha,
        existing_manifest_sha,
        existing_limits,
    )) = existing
    {
        if token.is_empty()
            || existing_request != record.id.as_str()
            || existing_sha != request_sha256
            || existing_input_sha != input_sha256
            || existing_manifest_sha.as_deref() != Some(input_manifest.sha256.as_str())
            || existing_limits.as_deref() != Some(encoded_limits.as_str())
        {
            return Err(invalid("the idempotency key belongs to another request"));
        }
        let status = attempt_status_conn(&transaction, &token, session_label)?;
        transaction.commit()?;
        return Ok(BeginResolutionAttempt::Existing(status));
    }

    let used = comparable_attempts(&transaction, &request.decision)?;
    if used >= MAX_SYNTHESIS_ATTEMPTS {
        transaction.commit()?;
        return Ok(BeginResolutionAttempt::BudgetExhausted(Allowance {
            limit: MAX_SYNTHESIS_ATTEMPTS,
            used,
        }));
    }

    let token = OperationId::mint()
        .map_err(|error| invalid(format!("could not mint resolution token: {error}")))?
        .as_str()
        .to_owned();
    transaction.execute(
        "INSERT INTO resolution_attempts
             (decision_key, kind, members, paths, request_record_id, resolver,
              charged_ms, async_token, client_key, session_label, attempt_number,
              request_sha256, input_sha256, input_manifest_sha256, dispatch_limits,
              async_state)
         VALUES (?1, ?2, ?3, ?4, ?5, 'external-session-label', ?6, ?7, ?8, ?9,
                 ?10, ?11, ?12, ?13, ?14, 'exported')",
        rusqlite::params![
            request.decision.key(),
            request.decision.kind,
            join_set(&request.decision.members),
            join_set(&request.decision.paths),
            record.id.as_str(),
            now_ms(),
            token,
            client_key,
            session_label,
            i64::from(used + 1),
            request_sha256,
            input_sha256,
            input_manifest.sha256,
            encoded_limits,
        ],
    )?;
    retain_attempt_inputs(&transaction, &token, record, &request)?;
    transaction.execute(
        "INSERT INTO object_pins(class,object_sha256,holder,until_ms,created_ms)
         VALUES('cited_evidence',?1,?2,NULL,?3)",
        rusqlite::params![
            manifest_digest.hex(),
            format!("resolution:{token}"),
            now_ms()
        ],
    )?;
    transaction.commit()?;

    let status = attempt_status_conn(store.read_connection(), &token, session_label)?;
    Ok(BeginResolutionAttempt::Started {
        status,
        request: Box::new(request),
        input_manifest,
    })
}

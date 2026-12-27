//! Resuming and settling an importing attempt.

use super::*;

/// Resume only the locally persisted response of an importing attempt. This
/// is recovery of the same single-use import, not a second agent dispatch.
pub fn resume_attempt_import(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    session_label: &str,
) -> Result<Resolution, ResolutionError> {
    validate_attempt_binding(token, "attempt token")?;
    validate_attempt_binding(session_label, "session label")?;
    let _archive = crate::collaboration_gc::archive_use(store)
        .map_err(|error| invalid(format!("archive retention: {error}")))?;
    let status = attempt_status(store, token, session_label)?;
    if status.state != ResolutionAttemptState::Importing {
        return Err(invalid("attempt has no import to resume"));
    }
    let response_sha256 = status
        .response_sha256
        .as_deref()
        .ok_or_else(|| invalid("importing attempt has no response digest"))?;
    let digest = ObjectDigest::from_bytes(parse_digest_hex(response_sha256)?);
    let response_bytes = collaboration_archive::read_object_bounded(
        store,
        &digest,
        usize::try_from(status.limits.max_response_bytes)
            .map_err(|_| invalid("stored response byte limit"))?,
    )?;
    let response = decode_response(&response_bytes)?;
    let identity = ResolverIdentity {
        name: "external-session-label".into(),
        version: session_label.into(),
    };
    let request = match load_request_bounded(
        store,
        repo,
        &status.request,
        request_record_limit(status.limits)?,
    ) {
        Ok(request) => match verify_attempt_inputs(&status, &request)
            .and_then(|()| load_attempt_manifest(store, &status, &request).map(|_| ()))
        {
            Ok(()) => Some(request),
            Err(error) => {
                let outcome = failed(after_dispatch(&error), format!("{}: {error}", error.code()));
                settle_async_attempt(store, token, session_label, response_sha256, &outcome, None)?;
                return Ok(Resolution {
                    outcome,
                    attempt: Some(status.attempt),
                    allowance: Allowance {
                        limit: MAX_SYNTHESIS_ATTEMPTS,
                        used: status.attempt,
                    },
                });
            }
        },
        Err(error) => {
            let outcome = failed(after_dispatch(&error), format!("{}: {error}", error.code()));
            settle_async_attempt(store, token, session_label, response_sha256, &outcome, None)?;
            return Ok(Resolution {
                outcome,
                attempt: Some(status.attempt),
                allowance: Allowance {
                    limit: MAX_SYNTHESIS_ATTEMPTS,
                    used: status.attempt,
                },
            });
        }
    };
    let request = request.expect("successful load returned a request");
    let outcome = match apply_response(
        store,
        repo,
        &request,
        Ok(response),
        &identity,
        status.attempt,
    ) {
        Ok(outcome) => outcome,
        Err(error) => failed(after_dispatch(&error), format!("{}: {error}", error.code())),
    };
    let result = match &outcome {
        ResolutionOutcome::Synthesized(synthesized) => Some((
            synthesized.group_record.clone(),
            synthesized.candidate.subject.clone(),
        )),
        ResolutionOutcome::Failed { .. } => None,
    };
    settle_async_attempt(
        store,
        token,
        session_label,
        response_sha256,
        &outcome,
        result.as_ref(),
    )?;
    Ok(Resolution {
        outcome,
        attempt: Some(status.attempt),
        allowance: Allowance {
            limit: MAX_SYNTHESIS_ATTEMPTS,
            used: attempts_used(store, &request.decision)?,
        },
    })
}

fn settle_async_attempt(
    store: &mut CollaborationStore,
    token: &str,
    session_label: &str,
    response_sha256: &str,
    outcome: &ResolutionOutcome,
    result: Option<&(RecordRef, SourceSnapshotId)>,
) -> Result<(), ResolutionError> {
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = attempt_status_conn(&transaction, token, session_label)?;
    if current.state != ResolutionAttemptState::Importing
        || current.response_sha256.as_deref() != Some(response_sha256)
    {
        return Err(invalid("attempt import state changed during validation"));
    }
    if let Some((record, snapshot)) = result {
        let holder = format!("resolution:{token}");
        transaction.execute(
            "INSERT INTO reader_leases(target_kind,target,holder,until_ms,created_ms)
             VALUES('snapshot',?1,?2,?3,?4)",
            rusqlite::params![snapshot.as_str(), holder, i64::MAX, now_ms()],
        )?;
        transaction.execute(
            "INSERT INTO object_pins(class,object_sha256,holder,until_ms,created_ms)
             VALUES('cited_evidence',?1,?2,NULL,?3)",
            rusqlite::params![record.object.hex(), holder, now_ms()],
        )?;
    }
    let (result_id, result_sha) = result
        .map(|(record, _)| (Some(record.id.as_str()), Some(record.object.hex())))
        .unwrap_or((None, None));
    transaction.execute(
        "UPDATE resolution_attempts
         SET outcome=?2, detail=?3, result_record_id=?4, result_sha256=?5,
             async_state='settled'
         WHERE async_token=?1 AND async_state='importing' AND response_sha256=?6",
        rusqlite::params![
            token,
            outcome.code(),
            outcome_detail(outcome),
            result_id,
            result_sha,
            response_sha256,
        ],
    )?;
    transaction.commit()?;
    Ok(())
}

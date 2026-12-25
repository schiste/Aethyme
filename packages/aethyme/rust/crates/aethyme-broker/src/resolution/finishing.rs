//! Persisting a response and finishing its attempt.

use super::*;

/// Import a response envelope previously bound to the durable attempt. The
/// status is re-read immediately before import to reject stale or retargeted
/// packets; normal proposal validation and single-use settlement still apply.
/// A synthesized result remains an unverified candidate for the controller's
/// independent checks and acceptance gates.
pub fn finish_bound_attempt(
    store: &mut CollaborationStore,
    repo: &Path,
    bound: &BoundResolutionResponse,
) -> Result<Resolution, ResolutionError> {
    let current = attempt_status(store, &bound.token, &bound.session_label)?;
    if current.request != bound.request
        || current.input_manifest_sha256 != bound.input_manifest_sha256
    {
        return Err(invalid("response envelope attempt binding changed"));
    }
    finish_attempt(
        store,
        repo,
        &bound.token,
        &bound.session_label,
        &bound.response,
    )
}

/// Persist one response by content digest and then run the common proposal
/// checks. The response object is pinned before its status becomes importing;
/// retrying after a crash can only load that exact object, never dispatch again.
fn finish_attempt(
    store: &mut CollaborationStore,
    repo: &Path,
    token: &str,
    session_label: &str,
    response: &Response,
) -> Result<Resolution, ResolutionError> {
    validate_attempt_binding(token, "attempt token")?;
    validate_attempt_binding(session_label, "session label")?;
    let existing = attempt_status(store, token, session_label)?;
    let encoded = encode_response(
        response,
        usize::try_from(existing.limits.max_response_bytes)
            .map_err(|_| invalid("stored response byte limit"))?,
    )?;
    let response_digest = ObjectDigest::of(&encoded);
    let response_sha256 = response_digest.hex();
    match existing.state {
        ResolutionAttemptState::Exported => {
            return Err(invalid("attempt must be marked dispatching before import"));
        }
        ResolutionAttemptState::Settled => {
            return Err(invalid("response was already imported"));
        }
        ResolutionAttemptState::Importing
            if existing.response_sha256.as_deref() != Some(response_sha256.as_str()) =>
        {
            return Err(invalid(
                "a different response is already bound to this attempt",
            ));
        }
        _ => {}
    }
    {
        let _archive = crate::collaboration_gc::archive_use(store)
            .map_err(|error| invalid(format!("archive retention: {error}")))?;
        let published = collaboration_archive::put_object(store, &encoded)?;
        if published != response_digest {
            return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
                digest: response_digest.hex(),
            }));
        }
        let transaction = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = attempt_status_conn(&transaction, token, session_label)?;
        match current.state {
            ResolutionAttemptState::Exported => {
                return Err(invalid("attempt must be marked dispatching before import"));
            }
            ResolutionAttemptState::Dispatching | ResolutionAttemptState::OutcomeUnknown => {
                transaction.execute(
                    "UPDATE resolution_attempts
                     SET async_state='importing', response_sha256=?2, detail=NULL
                     WHERE async_token=?1 AND session_label=?3
                       AND async_state IN ('dispatching','outcome_unknown')",
                    rusqlite::params![token, response_digest.hex(), session_label],
                )?;
                transaction.execute(
                    "INSERT INTO object_pins(class,object_sha256,holder,until_ms,created_ms)
                     VALUES('cited_evidence',?1,?2,NULL,?3)",
                    rusqlite::params![
                        response_digest.hex(),
                        format!("resolution:{token}"),
                        now_ms()
                    ],
                )?;
            }
            ResolutionAttemptState::Importing
                if current.response_sha256.as_deref() == Some(response_sha256.as_str()) => {}
            ResolutionAttemptState::Importing => {
                return Err(invalid(
                    "a different response is already bound to this attempt",
                ));
            }
            ResolutionAttemptState::Settled => {
                return Err(invalid("response was already imported"));
            }
        }
        transaction.commit()?;
    }
    resume_attempt_import(store, repo, token, session_label)
}

pub(super) fn outcome_detail(outcome: &ResolutionOutcome) -> Option<&str> {
    match outcome {
        ResolutionOutcome::Synthesized(_) => None,
        ResolutionOutcome::Failed { detail, .. } => Some(detail),
    }
}

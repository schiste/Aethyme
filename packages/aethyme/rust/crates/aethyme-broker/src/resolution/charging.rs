//! Charging one attempt against the allowance.

use super::*;

/// The managed route must preserve the exact manifest and stable idempotency
/// key on the same shared comparable-attempt row used by manual resolution.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ManagedChargeContext<'a> {
    pub(crate) input_manifest: ObjectDigest,
    pub(crate) client_key: &'a OperationId,
    pub(crate) async_token: &'a OperationId,
    pub(crate) input_sha256: &'a str,
    pub(crate) limits: DispatchLimits,
}

#[derive(Debug)]
pub(super) struct AttemptChargeMetadata {
    pub(super) request_sha256: String,
    pub(super) input_sha256: String,
    pub(super) input_manifest_sha256: String,
    pub(super) client_key: String,
    pub(super) async_token: String,
    pub(super) dispatch_limits: String,
}

/// Insert one managed charge through the same decision/cap check as manual
/// resolution. Managed rows begin as exported; the admission caller advances
/// them to dispatching after it writes the reservation and its bindings. The
/// caller owns the Immediate transaction and initializes the resolution
/// ledger before invoking this helper.
pub(crate) fn charge_managed_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    request: &ResolutionRequest,
    context: ManagedChargeContext<'_>,
) -> Result<Option<(u32, i64)>, ResolutionError> {
    validate_attempt_binding(context.client_key.as_str(), "client key")?;
    validate_attempt_binding(context.async_token.as_str(), "attempt token")?;
    let limits = context.limits.validate()?;
    let record = request.record();
    let metadata = AttemptChargeMetadata {
        request_sha256: record.object.hex(),
        input_sha256: context.input_sha256.to_owned(),
        input_manifest_sha256: context.input_manifest.hex(),
        client_key: context.client_key.as_str().to_owned(),
        async_token: context.async_token.as_str().to_owned(),
        dispatch_limits: limits.canonical_ledger_value(),
    };
    charge_in_transaction_with_metadata(
        transaction,
        request,
        record,
        "local-managed-resolution",
        Some(&metadata),
    )
}

pub(super) fn charge_in_transaction_with_metadata(
    transaction: &rusqlite::Transaction<'_>,
    request: &ResolutionRequest,
    record: &RecordRef,
    resolver: &str,
    metadata: Option<&AttemptChargeMetadata>,
) -> Result<Option<(u32, i64)>, ResolutionError> {
    if request.record() != record {
        return Err(invalid(
            "charged request reference differs from its archived record",
        ));
    }
    let decision = &request.decision;
    let used = comparable_attempts(transaction, decision)?;
    if used >= MAX_SYNTHESIS_ATTEMPTS {
        return Ok(None);
    }
    let request_sha256 = metadata.map(|metadata| metadata.request_sha256.as_str());
    let input_sha256 = metadata.map(|metadata| metadata.input_sha256.as_str());
    let input_manifest_sha256 = metadata.map(|metadata| metadata.input_manifest_sha256.as_str());
    let client_key = metadata.map(|metadata| metadata.client_key.as_str());
    let async_token = metadata.map(|metadata| metadata.async_token.as_str());
    let dispatch_limits = metadata.map(|metadata| metadata.dispatch_limits.as_str());
    transaction.execute(
        "INSERT INTO resolution_attempts
             (decision_key, kind, members, paths, request_record_id, resolver, charged_ms,
              attempt_number, request_sha256, input_sha256, input_manifest_sha256,
              client_key, async_token, dispatch_limits, async_state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        rusqlite::params![
            decision.key(),
            decision.kind,
            join_set(&decision.members),
            join_set(&decision.paths),
            record.id.as_str(),
            resolver,
            now_ms(),
            i64::from(used + 1),
            request_sha256,
            input_sha256,
            input_manifest_sha256,
            client_key,
            async_token,
            dispatch_limits,
            if metadata.is_some() {
                "exported"
            } else {
                "dispatching"
            },
        ],
    )?;
    let row = transaction.last_insert_rowid();
    Ok(Some((used + 1, row)))
}

/// Charge one attempt before dispatch, so a crash never refunds it. `None`
/// means the shared allowance is spent; otherwise return its number and the
/// ledger row to settle.
pub(super) fn charge(
    store: &mut CollaborationStore,
    request: &ResolutionRequest,
    record: &RecordRef,
    resolver: &str,
) -> Result<Option<(u32, i64)>, ResolutionError> {
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    initialize_ledger_in_transaction(&transaction)?;
    let charge = charge_in_transaction(&transaction, request, record, resolver)?;
    transaction.commit()?;
    Ok(charge)
}

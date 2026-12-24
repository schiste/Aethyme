//! Observing the provider and building a receipt.

use super::*;

/// Read actual provider state once. Never retries a merge/write: publication
/// uncertainty remains in the native write journal, independent of this read.
pub fn observe(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    binding: &RecordId,
) -> Result<AcceptanceReceipt, AcceptanceError> {
    observe_with(store, owner, broker, carrier, binding, None)
}

pub(super) fn observe_with(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    binding: &RecordId,
    fixture: Option<&ProviderFixture>,
) -> Result<AcceptanceReceipt, AcceptanceError> {
    let _authority = target::authorize(store, owner)?;
    let binding = load(store, binding)?;
    let spec = &binding.spec;
    let intent = transport::load(store, &id(&spec.intent)?)?;
    check_owner(store, owner, &intent)?;
    transport::route(carrier, &intent)?;
    carrier.check_broker(broker)?;
    if spec.epoch != owner.authority_epoch().as_str() {
        return Err(invalid("binding epoch"));
    }
    // Reserve a sequence before I/O; a killed observer consumes its finite slot.
    let control = rusqlite::Transaction::new_unchecked(
        store.read_connection(),
        TransactionBehavior::Immediate,
    )?;
    let count: i64 = control.query_row(
        "SELECT count(*) FROM local_acceptance_receipts WHERE binding=?1",
        [binding.id.as_str()],
        |r| r.get(0),
    )?;
    // Interrupted slots are records too; the pending row is never an acceptance.
    if count >= i64::from(spec.max_observations) {
        return Err(AcceptanceError::Exhausted);
    }
    let sequence = (count + 1) as u8;
    let pending = receipt_spec(
        &binding,
        &intent,
        sequence,
        ProviderDecision::Unavailable,
        None,
        None,
        None,
        now()?,
    );
    let record = canonical(&RECEIPT, &pending)?;
    control.execute(
        "INSERT INTO local_acceptance_receipts VALUES(?1,?2,?3)",
        params![
            record.id().as_str(),
            binding.id.as_str(),
            record.canonical_bytes()
        ],
    )?;
    control.commit()?;
    let mut receipt = pending.clone();
    let observed = read_provider(store, broker, carrier, &binding, &intent, fixture);
    match observed {
        Ok((decision, commit, tree, digest)) => {
            receipt.decision = decision;
            receipt.accepted_commit = commit;
            receipt.accepted_tree = tree;
            receipt.provider_digest = digest;
        }
        Err(AcceptanceError::Unavailable)
        | Err(AcceptanceError::Io(_))
        | Err(AcceptanceError::Git(_))
        | Err(AcceptanceError::Json(_)) => {}
        Err(error) => return Err(error),
    }
    // Native route configuration may have changed during reads. Historical data
    // is recorded only under the pinned route; a change requires reappointment.
    transport::route(carrier, &intent)?;
    let record = canonical(&RECEIPT, &receipt)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM local_acceptance_receipts WHERE id=?1",
        [canonical(&RECEIPT, &pending)?.id().as_str()],
    )?;
    tx.execute(
        "INSERT INTO local_acceptance_receipts VALUES(?1,?2,?3)",
        params![
            record.id().as_str(),
            binding.id.as_str(),
            record.canonical_bytes()
        ],
    )?;
    tx.execute(
        "UPDATE local_acceptance_bindings SET last_receipt=?2 WHERE id=?1",
        params![binding.id.as_str(), record.id().as_str()],
    )?;
    tx.commit()?;
    Ok(AcceptanceReceipt {
        id: record.id(),
        spec: receipt,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn receipt_spec(
    binding: &AcceptanceBinding,
    intent: &Intent,
    sequence: u8,
    decision: ProviderDecision,
    accepted_commit: Option<String>,
    accepted_tree: Option<String>,
    provider_digest: Option<String>,
    observed_ms: i64,
) -> ReceiptSpec {
    ReceiptSpec {
        profile: PROFILE.into(),
        binding: binding.id.to_string(),
        intent: intent.id.to_string(),
        revision: intent.spec.revision.clone(),
        source: intent.spec.source.clone(),
        candidate_commit: intent.spec.commit.clone(),
        candidate_tree: intent.spec.tree.clone(),
        policy_commit: binding.spec.policy_commit.clone(),
        config_digest: binding.spec.config_digest.clone(),
        route: binding.spec.route.clone(),
        peer: intent.spec.peer.clone(),
        base_ref: binding.spec.base_ref.clone(),
        decision,
        accepted_commit,
        accepted_tree,
        provider_digest,
        observed_ms,
        sequence,
    }
}

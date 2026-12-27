//! Qualifying a receipt.

use super::*;

pub fn last_receipt(
    store: &CollaborationStore,
    binding: &RecordId,
) -> Result<Option<AcceptanceReceipt>, AcceptanceError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let b = load(store, binding)?;
    let row:Option<(String,Vec<u8>)>=store.read_connection().query_row("SELECT r.id,r.body FROM local_acceptance_bindings b JOIN local_acceptance_receipts r ON r.id=b.last_receipt AND r.binding=b.id WHERE b.id=?1",[binding.as_str()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((rid, body)) = row else {
        return Ok(None);
    };
    let rec = Record::decode(&body, &[&RECEIPT]).map_err(|_| invalid("receipt schema"))?;
    let raw: serde_json::Value = serde_json::from_slice(&body)?;
    let spec: ReceiptSpec = serde_json::from_value(raw["spec"].clone())?;
    let intent = transport::load(store, &id(&b.spec.intent)?)?;
    if rec.id().as_str() != rid
        || rec.canonical_bytes() != body
        || spec
            != receipt_spec(
                &b,
                &intent,
                spec.sequence,
                spec.decision,
                spec.accepted_commit.clone(),
                spec.accepted_tree.clone(),
                spec.provider_digest.clone(),
                spec.observed_ms,
            )
        || spec.sequence == 0
        || spec.sequence > b.spec.max_observations
    {
        return Err(invalid("historical receipt subject"));
    }
    Ok(Some(AcceptanceReceipt { id: rec.id(), spec }))
}

/// Grant only after a fresh native read and a current complete verifier pass.
/// No incoming receipt or caller-provided provider response can call this path.
#[allow(clippy::too_many_arguments)]
pub fn qualify<'a>(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    binding: &RecordId,
    execution: &'a ExecutionSnapshot,
    artifact: &'a SealedArtifact,
    permit: &'a ProducerPermit,
    evidence: &'a TrustedEvidence,
) -> Result<QualifiedAcceptance<'a>, AcceptanceError> {
    let receipt = observe(store, owner, broker, carrier, binding)?;
    qualify_receipt(
        store, owner, binding, execution, artifact, permit, evidence, receipt,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn qualify_receipt<'a>(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    binding: &RecordId,
    execution: &'a ExecutionSnapshot,
    artifact: &'a SealedArtifact,
    permit: &'a ProducerPermit,
    evidence: &'a TrustedEvidence,
    receipt: AcceptanceReceipt,
) -> Result<QualifiedAcceptance<'a>, AcceptanceError> {
    let b = load(store, binding)?;
    let _trusted = verifier::acceptance_guard(store, owner, execution, artifact, permit, evidence)?;
    let revision = target::load_revision(store, execution.target_revision())?;
    if receipt.spec.decision != ProviderDecision::Accepted
        || last_receipt(store, binding)?.as_ref() != Some(&receipt)
        || receipt.spec.revision != execution.target_revision().as_str()
        || receipt.spec.source != execution.spec().candidate_source
        || b.spec.verifier_policy != revision.spec.acceptance_policy
        || permit.policy().record()?.id().as_str() != b.spec.verifier_policy
        || receipt.spec.accepted_tree.as_deref() != Some(&receipt.spec.candidate_tree)
    {
        return Err(AcceptanceError::NotAccepted);
    }
    let inventory_id = id(&execution.spec().assertion_inventory)?;
    let inventory_object = inventory_object_for_execution(store, execution)?;
    let inventory_bytes = archive::read_object_bounded(store, &inventory_object, 4 * 1024 * 1024)?;
    let inventory = verifier::AssertionInventory::decode(&inventory_bytes)?;
    if inventory.id() != inventory_id || inventory.canonical_bytes() != inventory_bytes {
        return Err(invalid("verifier inventory object identity"));
    }
    let record = canonical(
        &QUALIFICATION,
        &serde_json::json!({
            "binding":binding.as_str(),
            "receipt":receipt.id.as_str(),
            "evidence":evidence.reference().id.as_str(),
            "execution":execution.id().as_str(),
            "execution_object_sha256":execution.reference().object.hex(),
            "inventory_object_sha256":inventory_object.hex(),
            "artifact_object_sha256":artifact.record_object().hex(),
            "epoch":owner.authority_epoch().as_str(),
            "expires_ms":evidence.expires_ms()
        }),
    )?;
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    target::retain_artifacts(store, owner, execution.target_revision(), &[], &[object])?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state: (Option<String>, String) = tx.query_row(
        "SELECT active_revision,phase FROM local_targets WHERE target=?1",
        [owner.target()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if state
        != (
            Some(execution.target_revision().to_string()),
            "verifying".into(),
        )
        || now()? >= evidence.expires_ms()
    {
        return Err(AcceptanceError::NotAccepted);
    }
    tx.execute(
        "INSERT OR IGNORE INTO local_acceptance_qualifications VALUES(?1,?2,?3)",
        params![
            record.id().as_str(),
            binding.as_str(),
            record.canonical_bytes()
        ],
    )?;
    // Qualification is permission for the exact candidate; the controller keeps
    // its explicit disposition transition separate until handoff integration.
    tx.commit()?;
    Ok(QualifiedAcceptance {
        id: record.id(),
        receipt,
        evidence,
        execution,
        artifact,
        permit,
    })
}

//! Verifying a historical completion.

use super::*;

/// Revalidate an accepted completion's historical qualification without
/// querying provider state. A qualification row can be written only by
/// qualify_receipt, after its private QualifiedAcceptance capability has
/// passed the current verifier guard and its exact receipt is accepted. We
/// verify that sealed-row identity and successful evidence chain here, but
/// deliberately do not turn it into a present grant, permit, or settlement.
pub(crate) fn verify_historical_completion(
    store: &CollaborationStore,
    completion: &HistoricalCompletionIdentity,
) -> Result<(), AcceptanceError> {
    let _archive = crate::collaboration_gc::archive_use(store).map_err(AcceptanceError::Io)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let completion_id = id(&completion.completion)?;
    let qualification_id = id(&completion.qualification)?;
    let expected_receipt_id = id(&completion.receipt)?;
    let expected_wave_id = id(&completion.wave)?;
    let expected_revision_id = id(&completion.revision)?;
    let expected_epoch_id = id(&completion.epoch)?;
    let expected_source =
        aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&completion.source)
            .map_err(|_| invalid("historical completion source"))?;
    let candidate_commit = sha(&completion.candidate_commit)?;
    let candidate_tree = sha(&completion.candidate_tree)?;
    let accepted_commit = sha(&completion.accepted_commit)?;
    let accepted_tree = sha(&completion.accepted_tree)?;
    if completion.target.trim().is_empty()
        || completion.issuer.trim().is_empty()
        || candidate_tree != accepted_tree
    {
        return Err(invalid("historical completion identity"));
    }

    let stored_completion = crate::local_controller::load(store, &completion_id)
        .map_err(|_| invalid("historical completion record"))?;
    if stored_completion.target != completion.target
        || stored_completion.revision != completion.revision
        || stored_completion.epoch != completion.epoch
        || stored_completion.wave != completion.wave
        || stored_completion.source != completion.source
        || stored_completion.candidate_commit != completion.candidate_commit
        || stored_completion.candidate_tree != completion.candidate_tree
        || stored_completion.qualification != completion.qualification
        || stored_completion.acceptance_receipt != completion.receipt
        || stored_completion.accepted_commit != completion.accepted_commit
        || stored_completion.accepted_tree != completion.accepted_tree
    {
        return Err(invalid("historical completion identity"));
    }
    let completion_bytes: Vec<u8> = store.read_connection().query_row(
        "SELECT body FROM local_controller_completions WHERE id=?1",
        [completion_id.as_str()],
        |row| row.get(0),
    )?;
    let completion_object = ObjectDigest::of(&completion_bytes);
    if archive::read_object(store, &completion_object)? != completion_bytes
        || !completion_rooted(store, &completion_id, "object", &completion_object.hex())?
    {
        return Err(invalid("historical completion is not retained"));
    }

    let (qualification_binding, qualification_bytes): (String, Vec<u8>) = store
        .read_connection()
        .query_row(
            "SELECT binding,body FROM local_acceptance_qualifications WHERE id=?1",
            [qualification_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(AcceptanceError::Missing)?;
    let qualification_record = Record::decode(&qualification_bytes, &[&QUALIFICATION])
        .map_err(|_| invalid("historical qualification record"))?;
    let qualification_value: serde_json::Value = serde_json::from_slice(&qualification_bytes)?;
    let qualification: HistoricalQualificationSpec =
        serde_json::from_value(qualification_value["spec"].clone())
            .map_err(|_| invalid("historical qualification payload"))?;
    let binding_id = id(&qualification.binding)?;
    let evidence_id = id(&qualification.evidence)?;
    let execution_id = id(&qualification.execution)?;
    let execution_object = historical_object_digest(
        qualification.execution_object_sha256.as_deref(),
        "execution",
    )?;
    let inventory_object = historical_object_digest(
        qualification.inventory_object_sha256.as_deref(),
        "assertion inventory",
    )?;
    let artifact_object = historical_object_digest(
        qualification.artifact_object_sha256.as_deref(),
        "sealed artifact",
    )?;
    let qualification_object = archive::ObjectDigest::of(&qualification_bytes);
    let qualification_object_retained = archive::read_object(store, &qualification_object)?;
    let qualification_rooted =
        completion_rooted(store, &completion_id, "object", &qualification_object.hex())?;
    if qualification_record.id() != qualification_id
        || qualification_record.canonical_bytes() != qualification_bytes
        || qualification_object_retained != qualification_bytes
        || !qualification_rooted
        || qualification_binding != binding_id.as_str()
        || qualification.receipt != expected_receipt_id.as_str()
        || qualification.epoch != expected_epoch_id.as_str()
        || qualification.expires_ms <= 0
    {
        return Err(invalid("historical qualification identity"));
    }

    let binding = load(store, &binding_id)?;
    if binding.spec().revision != completion.revision
        || binding.spec().epoch != expected_epoch_id.as_str()
        || binding.spec().intent.is_empty()
    {
        return Err(invalid("historical acceptance binding"));
    }
    let intent_id = id(&binding.spec().intent)?;
    let intent = transport::load(store, &intent_id)?;
    if intent.id != intent_id
        || intent.spec.target != completion.target
        || intent.spec.issuer != completion.issuer
        || intent.spec.epoch != expected_epoch_id.as_str()
        || intent.spec.revision != completion.revision
        || intent.spec.wave != expected_wave_id.as_str()
        || intent.spec.source != expected_source.as_str()
        || intent.spec.commit != candidate_commit.as_str()
        || intent.spec.tree != candidate_tree.as_str()
    {
        return Err(invalid("historical acceptance intent"));
    }

    let (receipt_binding, receipt_bytes): (String, Vec<u8>) = store
        .read_connection()
        .query_row(
            "SELECT binding,body FROM local_acceptance_receipts WHERE id=?1",
            [expected_receipt_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(AcceptanceError::Missing)?;
    let receipt_record = Record::decode(&receipt_bytes, &[&RECEIPT])
        .map_err(|_| invalid("historical receipt record"))?;
    let receipt_value: serde_json::Value = serde_json::from_slice(&receipt_bytes)?;
    let receipt_spec: ReceiptSpec = serde_json::from_value(receipt_value["spec"].clone())
        .map_err(|_| invalid("historical receipt payload"))?;
    if receipt_record.id() != expected_receipt_id
        || receipt_record.canonical_bytes() != receipt_bytes
        || receipt_binding != binding.id().as_str()
        || receipt_spec.profile != PROFILE
        || receipt_spec.binding != binding.id().as_str()
        || receipt_spec.intent != intent.id.as_str()
        || receipt_spec.revision != completion.revision
        || receipt_spec.source != expected_source.as_str()
        || receipt_spec.candidate_commit != candidate_commit.as_str()
        || receipt_spec.candidate_tree != candidate_tree.as_str()
        || receipt_spec.policy_commit != binding.spec().policy_commit
        || receipt_spec.config_digest != binding.spec().config_digest
        || receipt_spec.route != binding.spec().route
        || receipt_spec.peer != intent.spec.peer
        || receipt_spec.base_ref != binding.spec().base_ref
        || receipt_spec.decision != ProviderDecision::Accepted
        || receipt_spec.accepted_commit.as_deref() != Some(accepted_commit.as_str())
        || receipt_spec.accepted_tree.as_deref() != Some(accepted_tree.as_str())
        || receipt_spec.sequence == 0
        || receipt_spec.sequence > binding.spec().max_observations
        || receipt_spec.observed_ms <= 0
    {
        return Err(invalid("historical accepted receipt binding"));
    }

    let execution = crate::execution_snapshot::load_from_completion(
        store,
        &crate::execution_snapshot::SnapshotRef {
            id: execution_id.clone(),
            object: execution_object,
        },
        &completion_id,
    )?;
    if execution.target_revision() != &expected_revision_id
        || execution.spec().candidate_source != expected_source.as_str()
    {
        return Err(invalid("historical acceptance execution"));
    }

    let (
        evidence_object_hex,
        evidence_revision,
        evidence_producer,
        evidence_generation,
        evidence_issued_ms,
        evidence_expires_ms,
        evidence_bytes,
    ): (String, String, String, i64, i64, i64, Vec<u8>) = store
        .read_connection()
        .query_row(
            "SELECT object,revision,producer,generation,issued_ms,expires_ms,body
             FROM local_verification_evidence WHERE id=?1",
            [evidence_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(AcceptanceError::Missing)?;
    if evidence_bytes.len() > 1024 * 1024 {
        return Err(invalid("historical evidence size"));
    }
    let evidence_object =
        archive::parse_digest(&evidence_object_hex).ok_or_else(|| invalid("evidence object"))?;
    let evidence_record = Record::decode(&evidence_bytes, &[&HISTORICAL_EVIDENCE])
        .map_err(|_| invalid("historical evidence record"))?;
    let evidence_value: serde_json::Value = serde_json::from_slice(&evidence_bytes)?;
    let evidence: HistoricalEvidenceBody =
        serde_json::from_value(evidence_value["observation"].clone())
            .map_err(|_| invalid("historical evidence payload"))?;
    let artifact_id = id(&evidence.artifact)?;
    let output_snapshot =
        aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&evidence.output)
            .map_err(|_| invalid("historical evidence output"))?;
    let rooted = completion_rooted(store, &completion_id, "object", &evidence_object_hex)?;
    let retained_evidence = archive::read_object(store, &evidence_object)?;
    let inventory_id = id(&execution.spec().assertion_inventory)?;
    let harness_id =
        aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&execution.spec().harness)
            .map_err(|_| invalid("historical verifier harness"))?;
    let harness_manifest_bytes =
        archive::read_object(store, &ObjectDigest::of_snapshot(&harness_id))?;
    let harness_manifest =
        archive::parse_manifest(&harness_manifest_bytes).ok_or(AcceptanceError::Missing)?;
    let inventory_entry = harness_manifest
        .entries()
        .iter()
        .find(|entry| entry.path() == b"harness/inventory.json")
        .ok_or_else(|| invalid("historical verifier inventory file"))?;
    let inventory_embedded = inventory_entry.kind()
        == aethyme_contracts::experimental_v0::source_snapshot::EntryKind::Regular
        && ObjectDigest::from_bytes(*inventory_entry.content_sha256()) == inventory_object;
    if !inventory_embedded {
        return Err(invalid("historical verifier inventory object identity"));
    }
    let inventory_bytes = archive::read_object_bounded(store, &inventory_object, 4 * 1024 * 1024)?;
    let inventory = verifier::AssertionInventory::decode(&inventory_bytes)?;
    if inventory.id() != inventory_id || inventory.canonical_bytes() != inventory_bytes {
        return Err(invalid("historical verifier inventory record"));
    }
    let artifact_bytes = archive::read_object(store, &artifact_object)?;
    let artifact_record = Record::decode(&artifact_bytes, &[&HISTORICAL_ARTIFACT])
        .map_err(|_| invalid("historical artifact record"))?;
    let artifact_value: serde_json::Value = serde_json::from_slice(&artifact_bytes)?;
    let expected_packaging = format!(
        "sha256:{}",
        ObjectDigest::of(&serde_json::to_vec(&execution.spec().build)?).hex()
    );
    let artifact_rooted =
        completion_rooted(store, &completion_id, "object", &artifact_object.hex())?;
    let output_manifest_object = ObjectDigest::of_snapshot(&output_snapshot);
    let output_manifest_bytes = archive::read_object(store, &output_manifest_object)?;
    let output_manifest =
        archive::parse_manifest(&output_manifest_bytes).ok_or(AcceptanceError::Missing)?;
    let output_manifest_matches = output_manifest.id() == output_snapshot
        && output_manifest.manifest_bytes() == output_manifest_bytes;
    let mut output_closure_retained = completion_rooted(
        store,
        &completion_id,
        "object",
        &output_manifest_object.hex(),
    )?;
    for entry in output_manifest.entries() {
        let digest = ObjectDigest::from_bytes(*entry.content_sha256());
        output_closure_retained &=
            completion_rooted(store, &completion_id, "object", &digest.hex())?;
        archive::read_object(store, &digest)?;
    }
    let artifact_matches = artifact_record.id() == artifact_id
        && artifact_record.canonical_bytes() == artifact_bytes
        && artifact_value["execution"] == execution_id.as_str()
        && artifact_value["target_revision"] == completion.revision
        && artifact_value["output"] == output_snapshot.as_str()
        && artifact_value["packaging"] == expected_packaging
        && artifact_value["runtime"] == evidence.runtime
        && artifact_value["generation"]
            .as_str()
            .is_some_and(|generation| !generation.is_empty());
    let assertions_match = evidence.assertions.len() == inventory.cases().len()
        && inventory_embedded
        && inventory
            .cases()
            .iter()
            .zip(&evidence.assertions)
            .all(|(case, observed)| {
                case.exit_code == 0
                    && observed.id == case.id
                    && observed.outcome == verifier::VerificationOutcome::Passed
                    && observed.exit_code == Some(i32::from(case.exit_code))
                    && observed.stdout.as_deref() == Some(case.stdout.as_str())
                    && observed.stderr.as_deref() == Some(case.stderr.as_str())
            });
    if evidence_record.id() != evidence_id
        || evidence_record.canonical_bytes() != evidence_bytes
        || archive::ObjectDigest::of(&evidence_bytes) != evidence_object
        || retained_evidence != evidence_bytes
        || !rooted
        || !artifact_rooted
        || !output_closure_retained
        || !output_manifest_matches
        || !artifact_matches
        || evidence_revision != completion.revision
        || evidence_generation <= 0
        || evidence_issued_ms <= 0
        || evidence_expires_ms != qualification.expires_ms
        || evidence_expires_ms <= evidence_issued_ms
        || evidence.producer != evidence_producer
        || evidence.generation != evidence_generation.to_string()
        || evidence.epoch != expected_epoch_id.as_str()
        || evidence.revision != completion.revision
        || evidence.execution != execution_id.as_str()
        || evidence.candidate != expected_source.as_str()
        || evidence.policy != binding.spec().verifier_policy
        || evidence.harness != execution.spec().harness
        || evidence.inventory != execution.spec().assertion_inventory
        || evidence.runtime.trim().is_empty()
        || evidence.image.trim().is_empty()
        || evidence.profile != verifier::PROFILE
        || !lower_hex(&evidence.verification, 64)
        || evidence.result != verifier::VerificationOutcome::Passed
        || !assertions_match
    {
        return Err(invalid("historical qualified verifier evidence"));
    }

    Ok(())
}

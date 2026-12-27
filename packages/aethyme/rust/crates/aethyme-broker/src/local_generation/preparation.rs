//! Preparing a new generation.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Intent,
    Materialized,
    Durable,
}

/// Prepare an alternative workspace. The caller supplies native acceptance,
/// never a deserialized receipt. No command is launched and no old root is edited.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    grant: &QualifiedAcceptance<'_>,
    operation: &str,
    old: OldWorkspace,
) -> Result<PreparedGeneration, GenerationError> {
    prepare_with(
        store,
        owner,
        broker,
        carrier,
        grant,
        operation,
        old,
        &mut |_, _| Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_with(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    grant: &QualifiedAcceptance<'_>,
    operation: &str,
    mut old: OldWorkspace,
    hook: &mut impl FnMut(Stage, &mut CollaborationStore) -> Result<(), GenerationError>,
) -> Result<PreparedGeneration, GenerationError> {
    if !token(operation) {
        return Err(invalid("operation token"));
    }
    let _archive = collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    unchanged_old(store, &mut old)?;
    let mut spec = IntentSpec {
        profile: PROFILE.into(),
        operation: operation.into(),
        target: owner.target().into(),
        revision: grant.receipt().spec.revision.clone(),
        epoch: owner.authority_epoch().as_str().into(),
        qualification: grant.id().to_string(),
        acceptance_receipt: grant.receipt().id.to_string(),
        acceptance_binding: grant.receipt().spec.binding.clone(),
        source: grant.receipt().spec.source.clone(),
        accepted_commit: grant
            .receipt()
            .spec
            .accepted_commit
            .clone()
            .ok_or(GenerationError::Stale)?,
        accepted_tree: grant
            .receipt()
            .spec
            .accepted_tree
            .clone()
            .ok_or(GenerationError::Stale)?,
        old,
    };
    // Recovery needs new native proof, not possession of the original private
    // capability. Keep the original intent identity when that proof names the
    // same request, provider binding and exact source under the same epoch.
    let existing: Option<(String, Vec<u8>)> = store
        .read_connection()
        .query_row(
            "SELECT id,body FROM local_generations WHERE target=?1 AND operation=?2",
            params![owner.target(), operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((existing, body)) = existing {
        let old_spec: IntentSpec = decode(&INTENT, &id(&existing)?, &body)?;
        let mut comparison = spec.clone();
        comparison.qualification = old_spec.qualification.clone();
        comparison.acceptance_receipt = old_spec.acceptance_receipt.clone();
        if comparison != old_spec {
            return Err(invalid("operation was bound to another request"));
        }
        spec = old_spec;
    }
    let manifest = snapshot(store, &spec.source)?;
    current(store.read_connection(), owner, &spec)?;
    let intent = record(&INTENT, &spec)?;
    let generation = intent.id();
    // Release producer locks while copying bytes. The final fresh guard is the
    // issuance boundary; revocation/restore may proceed during materialization.
    acceptance::current_guard(store, owner, broker, carrier, grant)?.check_clock()?;
    {
        let _authority = target::authorize(store, owner)?;
        let intent_object = archive::put_object(store, &intent.canonical_bytes())?;
        let receipt_bytes: Vec<u8> = store.read_connection().query_row(
            "SELECT body FROM local_acceptance_receipts WHERE id=?1",
            [grant.receipt().id.as_str()],
            |r| r.get(0),
        )?;
        let receipt_object = archive::put_object(store, &receipt_bytes)?;
        let qualification: Vec<u8> = store.read_connection().query_row(
            "SELECT body FROM local_acceptance_qualifications WHERE id=?1",
            [grant.id().as_str()],
            |r| r.get(0),
        )?;
        let qualification_object = archive::put_object(store, &qualification)?;
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        current(&tx, owner, &spec)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT id,state FROM local_generations WHERE target=?1 AND operation=?2",
                params![owner.target(), operation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((existing, state)) = existing {
            if existing != generation.as_str() {
                return Err(invalid("operation was already bound to another generation"));
            }
            if state == "prepared" {
                tx.commit()?;
                return load_prepared(store, &generation);
            }
            if state != "intent" {
                return Err(GenerationError::Incomplete);
            }
        } else {
            tx.execute("INSERT INTO local_generations(id,target,operation,revision,epoch,state,body) VALUES(?1,?2,?3,?4,?5,'intent',?6)",params![generation.as_str(),owner.target(),operation,spec.revision,spec.epoch,intent.canonical_bytes()])?;
        }
        // Retain complete native provenance, including evidence/input/policy
        // records already rooted by this exact revision. These are historical
        // source promises, not copied current permissions or executable leases.
        tx.execute("INSERT OR IGNORE INTO local_generation_roots(generation,kind,reference) SELECT ?1,kind,reference FROM local_target_roots WHERE revision=?2",params![generation.as_str(),spec.revision])?;
        roots(&tx, &generation, "snapshot", &spec.source)?;
        for contribution in &spec.old.pending_contributions {
            roots(&tx, &generation, "contribution", contribution)?;
        }
        for object in [intent_object, receipt_object, qualification_object] {
            roots(&tx, &generation, "object", &object.hex())?;
        }
        tx.commit()?;
    }
    hook(Stage::Intent, store)?;
    let generations = store.project_dir().join("generations");
    private_directory(&generations)?;
    let dir = directory(store, &generation);
    // A previous partial directory is evidence; never overwrite or merge it.
    match std::fs::create_dir(&dir) {
        Ok(()) => crate::host_state::protect_host_state_path(&dir, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(GenerationError::Incomplete);
        }
        Err(e) => return Err(e.into()),
    }
    let root = dir.join("source");
    archive::reconstruct_bounded(
        store,
        &manifest.id(),
        &root,
        crate::execution_snapshot::RECONSTRUCTION_LIMITS,
    )?;
    let scratch = tempfile::tempdir_in(&dir)?;
    let (tree, commit) =
        crate::composer::generation_checkout(store, &root, scratch.path(), &manifest)?;
    if tree != spec.accepted_tree {
        return Err(GenerationError::Incomplete);
    }
    let mapping = PreparedSpec {
        profile: PROFILE.into(),
        generation: generation.to_string(),
        source: spec.source.clone(),
        provider_commit: spec.accepted_commit.clone(),
        tree,
        local_commit: commit.as_str().into(),
        git_metadata: crate::composer::generation_metadata_digest(&root)?,
    };
    verify_checkout(&root, &manifest, &mapping)?;
    hook(Stage::Materialized, store)?;
    drop(scratch);
    let receipt = record(&PREPARED, &mapping)?;
    write_sync(&dir.join("intent.json"), &intent.canonical_bytes())?;
    write_sync(&dir.join("prepared.json"), &receipt.canonical_bytes())?;
    check_generation_path(store, &generation)?;
    sync_tree(&dir)?;
    File::open(&generations)?.sync_all()?;
    hook(Stage::Durable, store)?;
    let guard = acceptance::current_guard(store, owner, broker, carrier, grant)?;
    check_generation_path(store, &generation)?;
    // Independent checks use the same held native owner and its original grant.
    verify_checkout(&root, &manifest, &mapping)?;
    let object = archive::put_object(store, &receipt.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    current(&tx, owner, &spec)?;
    guard.check_clock()?;
    tx.execute(
        "INSERT INTO local_generation_receipts(id,generation,body) VALUES(?1,?2,?3)",
        params![
            receipt.id().as_str(),
            generation.as_str(),
            receipt.canonical_bytes()
        ],
    )?;
    roots(&tx, &generation, "object", &object.hex())?;
    if tx.execute("UPDATE local_generations SET state='prepared',prepared_receipt=?1 WHERE id=?2 AND state='intent'",params![receipt.id().as_str(),generation.as_str()])?!=1{return Err(GenerationError::Stale);}
    tx.commit()?;
    Ok(PreparedGeneration {
        id: generation,
        intent: spec,
        receipt: receipt.id(),
        mapping,
        root,
    })
}

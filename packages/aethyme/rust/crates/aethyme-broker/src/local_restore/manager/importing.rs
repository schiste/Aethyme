//! Importing a bundle.

use super::*;

fn receipt(spec: &ImportSpec) -> Result<Record, RestoreError> {
    Ok(Record::decode(
        &serde_json::to_vec(&serde_json::json!({"schema":IMPORT.name,"spec":spec}))?,
        &[&IMPORT],
    )?)
}

fn pin(
    tx: &rusqlite::Transaction,
    holder: &str,
    digest: &ObjectDigest,
) -> Result<(), RestoreError> {
    tx.execute("INSERT INTO object_pins(class,object_sha256,holder,created_ms) VALUES('cited_evidence',?1,?2,?3)",params![digest.hex(),holder,crate::clock::epoch_ms()])?;
    Ok(())
}

pub fn import(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    binding: &ReceivingBinding,
    bundle: &VerifiedBundle,
) -> Result<HistoricalImport, RestoreError> {
    import_with(store, owner, binding, bundle, &mut || Ok(()))
}

pub(in super::super) fn import_with(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    binding: &ReceivingBinding,
    bundle: &VerifiedBundle,
    after_objects: &mut dyn FnMut() -> Result<(), RestoreError>,
) -> Result<HistoricalImport, RestoreError> {
    let _guard = target::authorize(store, owner)?;
    let _archive = gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    if native_spec(store, owner, bundle)? != binding.spec {
        return Err(RestoreError::Binding);
    }
    check_graph(&bundle.header, &bundle.objects)?;
    let record = receipt(&binding.spec)?;
    let id = record.id();
    let body = record.canonical_bytes();
    let header = canonical(&bundle.header)?;
    for bytes in bundle.objects.values() {
        archive::put_object(store, bytes)?;
    }
    let header_digest = archive::put_object(store, &header)?;
    let receipt_digest = archive::put_object(store, &body)?;
    after_objects()?;
    // A copied binding is data until the receiving native operator is checked
    // again. The external authority guard spans object publication and commit.
    if native_spec(store, owner, bundle)? != binding.spec {
        return Err(RestoreError::Binding);
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM local_imports WHERE id=?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        if existing != body {
            return Err(invalid("historical import identity"));
        }
    } else {
        let count: i64 = tx.query_row("SELECT count(*) FROM local_imports", [], |r| r.get(0))?;
        if count >= 128 {
            return Err(invalid("historical import capacity"));
        }
        tx.execute("INSERT INTO local_imports(id,bundle,target,epoch,body,header_sha256) VALUES(?1,?2,?3,?4,?5,?6)",params![id.as_str(),binding.spec.bundle,binding.spec.target,binding.spec.epoch,body,header_digest.hex()])?;
        for source in &bundle.header.sources {
            tx.execute(
                "INSERT INTO local_imported_sources(import_id,snapshot_id) VALUES(?1,?2)",
                params![id.as_str(), source],
            )?;
        }
        for record in &bundle.header.records {
            tx.execute("INSERT INTO local_imported_records(import_id,record_id,schema,object_sha256) VALUES(?1,?2,?3,?4)",params![id.as_str(),record.id,record.schema,record.object])?;
        }
        for object in &bundle.header.objects {
            pin(&tx, id.as_str(), &digest(&object.digest)?)?;
        }
        pin(&tx, id.as_str(), &header_digest)?;
        pin(&tx, id.as_str(), &receipt_digest)?;
    }
    tx.commit()?;
    show(store, &id)
}

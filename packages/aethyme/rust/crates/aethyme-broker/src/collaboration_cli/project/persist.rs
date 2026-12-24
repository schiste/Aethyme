//! Persisting a project binding.

use super::*;

pub(super) struct BindingPersistRequest<'a> {
    pub(super) descriptor: &'a ProjectDescriptor,
    pub(super) record_id: &'a RecordId,
    pub(super) object_digest: ObjectDigest,
    pub(super) head: &'a CommitOid,
    pub(super) bootstrap_snapshot: &'a SourceSnapshotId,
    pub(super) bootstrap_transition_sha256: &'a str,
    pub(super) bootstrap_transition: &'a FileIdentityTransition,
}

pub(super) fn persist_binding(
    store: &mut CollaborationStore,
    request: BindingPersistRequest<'_>,
) -> Result<&'static str, Failure> {
    let BindingPersistRequest {
        descriptor,
        record_id,
        object_digest,
        head,
        bootstrap_snapshot,
        bootstrap_transition_sha256,
        bootstrap_transition,
    } = request;
    let conn = store.connection();
    let transaction = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sqlite)?;
    type Binding = (String, String, String, String, String, String);
    let existing: Option<Binding> = transaction
        .query_row(
            "SELECT project_id,descriptor_record_id,descriptor_object_sha256,anchor_commit,
                    anchor_snapshot,confirmed_descriptor_record_id
             FROM local_project_bindings WHERE singleton=1",
            [],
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
        .optional()
        .map_err(sqlite)?;
    let expected_project = descriptor.project_id().as_str();
    let expected_snapshot = descriptor.anchor_snapshot().as_str();
    let expected_commit = descriptor.anchor_commit();
    let object_hex = object_digest.hex();
    if let Some(binding) = existing {
        if binding.0 != expected_project
            || binding.1 != record_id.as_str()
            || binding.2 != object_hex
            || binding.3 != expected_commit
            || binding.4 != expected_snapshot
            || binding.5 != record_id.as_str()
        {
            return Err(Failure::refused(
                "project_binding_conflict",
                "this local store is already bound to a different committed descriptor",
                "inspect the existing descriptor binding; a project mapping is never replaced implicitly",
            ));
        }
        validate_file_rows(&transaction, descriptor)?;
        transaction.commit().map_err(sqlite)?;
        return Ok("already_bound");
    }
    let unexpected: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM local_project_file_ids)",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if unexpected {
        return Err(Failure::domain(
            "sqlite",
            "file identity rows exist without a validated local project binding".into(),
        ));
    }
    let bound_ms: i64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Failure::domain("io", error.to_string()))?
        .as_millis()
        .try_into()
        .map_err(|_| {
            Failure::domain("io", "system timestamp exceeds SQLite integer range".into())
        })?;
    transaction
        .execute(
            "INSERT INTO local_project_bindings
             (singleton,project_id,descriptor_record_id,descriptor_object_sha256,anchor_commit,
              anchor_snapshot,confirmed_descriptor_record_id,committed_config_commit,
              bootstrap_snapshot,bootstrap_transition_sha256,bound_ms)
             VALUES (1,?1,?2,?3,?4,?5,?2,?6,?7,?8,?9)",
            rusqlite::params![
                expected_project,
                record_id.as_str(),
                object_hex,
                expected_commit,
                expected_snapshot,
                head.as_str(),
                bootstrap_snapshot.as_str(),
                bootstrap_transition_sha256,
                bound_ms,
            ],
        )
        .map_err(sqlite)?;
    let anchor_state = descriptor
        .initial_file_identity_state()
        .map_err(|error| Failure::domain("invalid_descriptor", error.to_string()))?;
    for file in anchor_state.files() {
        insert_identity_file_row(
            &transaction,
            expected_snapshot,
            file.path.as_slice(),
            file.kind,
            &file.content_sha256,
            file.file_id.as_str(),
        )?;
    }
    for file in bootstrap_transition.result_files() {
        insert_identity_file_row(
            &transaction,
            bootstrap_snapshot.as_str(),
            file.path.as_slice(),
            file.kind,
            &file.content_sha256,
            file.file_id.as_str(),
        )?;
    }
    transaction.commit().map_err(sqlite)?;
    Ok("bound")
}

fn insert_identity_file_row(
    transaction: &rusqlite::Transaction<'_>,
    snapshot: &str,
    path: &[u8],
    kind: EntryKind,
    content_sha256: &[u8; 32],
    file_id: &str,
) -> Result<(), Failure> {
    transaction
        .execute(
            "INSERT INTO local_project_file_ids
             (snapshot_id,path,file_id,mode,content_sha256) VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params![
                snapshot,
                path,
                file_id,
                kind.git_mode(),
                ObjectDigest::from_bytes(*content_sha256).hex()
            ],
        )
        .map_err(sqlite)?;
    Ok(())
}

fn validate_file_rows(
    transaction: &rusqlite::Transaction<'_>,
    descriptor: &ProjectDescriptor,
) -> Result<(), Failure> {
    let mut statement = transaction
        .prepare(
            "SELECT path,file_id,mode,content_sha256 FROM local_project_file_ids
             WHERE snapshot_id=?1 ORDER BY path",
        )
        .map_err(sqlite)?;
    let rows = statement
        .query_map([descriptor.anchor_snapshot().as_str()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(sqlite)?;
    let actual: Vec<_> = rows.collect::<Result<_, _>>().map_err(sqlite)?;
    let expected: Vec<_> = descriptor
        .files()
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                file.file_id.as_str().to_string(),
                file.kind.git_mode().to_string(),
                ObjectDigest::from_bytes(file.content_sha256).hex(),
            )
        })
        .collect();
    if actual != expected {
        return Err(Failure::domain(
            "sqlite",
            "stored anchor FileId rows differ from the validated descriptor".into(),
        ));
    }
    Ok(())
}

fn sqlite(error: rusqlite::Error) -> Failure {
    Failure::domain("sqlite", error.to_string())
}

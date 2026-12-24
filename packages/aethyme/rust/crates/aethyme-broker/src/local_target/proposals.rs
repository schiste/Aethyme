//! Proposing a revision.

use super::*;

pub(super) fn validate_proposal_inner(
    store: &CollaborationStore,
    spec: TargetSpec,
    allow_duplicate_lineage: bool,
) -> Result<TargetSpec, TargetError> {
    let spec = normalize_with_d10(spec, allow_duplicate_lineage)?;
    let _archive = archive_use(store)?;
    require_snapshot(store, &spec.baseline)?;
    for c in &spec.contributions {
        let lineage = record_id(&c.lineage)?;
        let retained = archive::retained_contribution(store, &lineage)?.ok_or_else(|| {
            ArchiveError::NotRetained {
                id: c.lineage.clone(),
            }
        })?;
        require_snapshot(store, retained.base.snapshot_id.as_str())?;
        require_snapshot(store, retained.result.snapshot_id.as_str())?;
    }
    let baseline_id = SourceSnapshotId::parse(&spec.baseline)
        .map_err(|_| TargetError::Invalid("baseline".into()))?;
    let baseline = archive::retained(store, &baseline_id)?.ok_or(TargetError::Missing)?;
    let catalog = spec.catalog()?;
    if let Err((reason, detail)) = crate::composer::validate_retained_selection(
        store,
        baseline,
        catalog,
        spec.selected.clone(),
    )? {
        return Err(TargetError::SelectionRefused { reason, detail });
    }
    Ok(spec)
}

/// Persist a proposal and retention roots in one transaction. It does not
/// select it or change a running target. Repeating identical input is idempotent.
pub fn propose_revision(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    spec: TargetSpec,
) -> Result<TargetRevision, TargetError> {
    propose_revision_inner(store, owner, spec, None)
}

/// Propose an experimental D10 target whose selected aliases each pin one
/// immutable contribution revision. The selected revision set is recorded in
/// the outer target hash; the existing TargetSpec and legacy capture IDs stay
/// unchanged.
pub fn propose_revision_with_d10_bindings(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    spec: TargetSpec,
    bindings: D10RevisionBindings,
) -> Result<TargetRevision, TargetError> {
    propose_revision_inner(store, owner, spec, Some(bindings))
}

fn propose_revision_inner(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    spec: TargetSpec,
    bindings: Option<D10RevisionBindings>,
) -> Result<TargetRevision, TargetError> {
    let _authority = authorize(store, owner)?;
    let _archive = archive_use(store)?;
    let spec = if bindings.is_some() {
        validate_d10_proposal(store, spec)?
    } else {
        validate_proposal(store, spec)?
    };
    let loaded = bindings
        .map(|bindings| revision::validate_bindings(store, &spec, bindings))
        .transpose()?;
    let mut body = serde_json::json!({
        "schema": TARGET_REVISION_SCHEMA_NAME,
        "target": owner.target,
        "issuer": owner.issuer,
        "spec": spec,
    });
    if let Some(loaded) = &loaded {
        body.as_object_mut()
            .expect("target record is an object")
            .insert(
                "revision_bindings".into(),
                serde_json::to_value(&loaded.bindings)?,
            );
    }
    let record = Record::decode(&serde_json::to_vec(&body)?, &[&TARGET_REVISION_SCHEMA])
        .map_err(|e| TargetError::Invalid(e.to_string()))?;
    let id = record.id();
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let released: Option<bool> = tx
        .query_row(
            "SELECT released FROM local_target_revisions WHERE revision = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if released == Some(true) {
        return Err(TargetError::Released);
    }
    tx.execute(
        "INSERT OR IGNORE INTO local_target_revisions (revision, target, body) VALUES (?1, ?2, ?3)",
        params![id.as_str(), owner.target, record.canonical_bytes()],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'snapshot', ?2)",
        (id.as_str(), &spec.baseline),
    )?;
    for c in &spec.contributions {
        tx.execute(
            "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'contribution', ?2)",
            (id.as_str(), &c.lineage),
        )?;
        let status = if spec.selected.contains(&c.id) {
            "pending"
        } else {
            "excluded"
        };
        tx.execute(
            "INSERT OR IGNORE INTO local_target_dispositions VALUES (?1, ?2, ?3, NULL)",
            (id.as_str(), &c.id, status),
        )?;
    }
    if let Some(loaded) = &loaded {
        for digest in &loaded.object_digests {
            tx.execute(
                "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'object', ?2)",
                (id.as_str(), digest.hex()),
            )?;
        }
    }
    tx.commit()?;
    Ok(TargetRevision {
        id,
        target: owner.target.clone(),
        issuer: owner.issuer.clone(),
        spec,
        revision_bindings: loaded.map(|loaded| loaded.bindings),
    })
}

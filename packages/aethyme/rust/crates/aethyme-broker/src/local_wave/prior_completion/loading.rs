//! Loading the binding to a prior completion.

use super::*;

pub(crate) fn load(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    wave: &Wave,
    pinned: &TargetRevision,
) -> Result<Option<Binding>, WaveError> {
    if wave.spec.target != owner.target() || wave.spec.issuer != owner.issuer() {
        return Err(WaveError::Stale);
    }
    load_for_identity(store, wave, pinned, owner.target(), owner.issuer())
}

/// Validate a retained wave binding without claiming that its historical
/// completion confers current authority. Callers must separately authorize
/// any present owner action.
pub(crate) fn load_retained(
    store: &CollaborationStore,
    wave: &Wave,
    pinned: &TargetRevision,
) -> Result<Option<Binding>, WaveError> {
    load_for_identity(store, wave, pinned, &wave.spec.target, &wave.spec.issuer)
}

fn load_for_identity(
    store: &CollaborationStore,
    wave: &Wave,
    pinned: &TargetRevision,
    target: &str,
    issuer: &str,
) -> Result<Option<Binding>, WaveError> {
    let Some(raw_key) = wave.spec.prior_completion.as_deref() else {
        return Ok(None);
    };
    if wave.spec.target != target
        || wave.spec.issuer != issuer
        || pinned.target != target
        || pinned.issuer != issuer
        || pinned.id.as_str() != wave.spec.revision
    {
        return Err(WaveError::Stale);
    }

    let key = id(raw_key)?;
    let (completion, previous) = accepted_completion(store, &key, wave.spec.sequence)?;
    if completion.target != target
        || previous.target != wave.spec.target
        || previous.issuer != issuer
        || previous.revision != completion.revision
    {
        return Err(WaveError::Stale);
    }
    let historical = historical_identity(&key, &completion, issuer);
    verify_historical_completion(store, &historical).map_err(|_| WaveError::Stale)?;
    verify_historical_source(store, &key, &completion, &previous)?;

    let relation = classify_revision_relation(
        &completion.revision,
        &wave.spec.revision,
        &completion.source,
        &wave.spec.baseline,
        &pinned.spec.baseline,
        &previous.selected,
        &wave.spec.selected,
    )?;
    let source = snapshot(&completion.source)?;
    let accepted_commit = CommitOid::parse(&completion.accepted_commit)?;
    if completion.accepted_tree != completion.candidate_tree {
        return Err(WaveError::Invalid(
            "prior completion accepted tree differs from its candidate tree".into(),
        ));
    }

    Ok(Some(Binding {
        key,
        completion,
        previous,
        relation,
        source,
        accepted_commit,
    }))
}

/// Select the newest proof-verified completion for this exact target issuer.
/// Same-revision history is preferred; cross-revision reuse is considered
/// only when its accepted source is the new revision's explicit baseline.
/// A matching but damaged newest proof is an error, never a reason to fall
/// back to an older completion.
pub(in super::super) fn latest_for_admission(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    pinned: &TargetRevision,
) -> Result<Option<RecordId>, WaveError> {
    if pinned.target != owner.target() || pinned.issuer != owner.issuer() {
        return Err(WaveError::Stale);
    }
    let find = |revision: Option<&str>| -> Result<Option<RecordId>, WaveError> {
        let connection = store.read_connection();
        let sql = if revision.is_some() {
            "SELECT c.id FROM local_controller_completions c
             JOIN local_waves w ON w.wave=c.wave
             JOIN local_targets t ON t.target=c.target
             WHERE c.target=?1 AND w.target=?1 AND w.phase='accepted'
               AND w.revision=?3
               AND t.issuer=?2
             ORDER BY w.sequence DESC,c.id DESC LIMIT 1"
        } else {
            "SELECT c.id FROM local_controller_completions c
             JOIN local_waves w ON w.wave=c.wave
             JOIN local_targets t ON t.target=c.target
             WHERE c.target=?1 AND w.target=?1 AND w.phase='accepted'
               AND w.revision<>?4 AND w.candidate_snapshot=?3
               AND t.issuer=?2
             ORDER BY w.sequence DESC,c.id DESC LIMIT 1"
        };
        let raw: Option<String> = if let Some(revision) = revision {
            connection
                .query_row(
                    sql,
                    rusqlite::params![owner.target(), owner.issuer(), revision],
                    |row| row.get(0),
                )
                .optional()?
        } else {
            connection
                .query_row(
                    sql,
                    rusqlite::params![
                        owner.target(),
                        owner.issuer(),
                        pinned.spec.baseline,
                        pinned.id.as_str(),
                    ],
                    |row| row.get(0),
                )
                .optional()?
        };
        raw.map(|raw| id(&raw)).transpose()
    };

    // Same-revision cumulative history wins. Only if none exists do we
    // consider a prior revision whose accepted source is this revision's
    // explicit baseline. Each query selects one newest candidate; a damaged
    // newest proof fails closed instead of falling back to an older row.
    let key = match find(Some(pinned.id.as_str()))? {
        Some(key) => Some(key),
        None => find(None)?,
    };
    let Some(key) = key else {
        return Ok(None);
    };
    let (completion, previous) = accepted_completion(store, &key, i64::MAX)?;
    if completion.target != owner.target()
        || previous.target != owner.target()
        || previous.issuer != owner.issuer()
        || (completion.revision != pinned.id.as_str() && completion.source != pinned.spec.baseline)
    {
        return Err(WaveError::Stale);
    }
    verify_historical_completion(
        store,
        &historical_identity(&key, &completion, owner.issuer()),
    )
    .map_err(|_| WaveError::Stale)?;
    verify_historical_source(store, &key, &completion, &previous)?;
    Ok(Some(key))
}

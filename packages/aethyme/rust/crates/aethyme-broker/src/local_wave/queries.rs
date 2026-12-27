//! Looking up a wave and ticking it.

use super::*;

/// Reference driver for an authorized event or timed tick. A notification is
/// optional: the action is derived from durable state. This invokes only the
/// provisional composer, never a verifier, resolver, model, or provider.
pub fn tick(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    policy: WavePolicy,
    now_ms: i64,
) -> Result<Run, WaveError> {
    let wave = match admit(store, owner, policy, now_ms)? {
        Admission::Frozen(wave) | Admission::Existing(wave) => wave,
        waiting => return Ok(Run::Waiting(waiting)),
    };
    let wave = if wave.phase == WavePhase::Frozen {
        compose(store, owner, repo, &wave.id)?
    } else {
        wave
    };
    Ok(match wave.phase {
        WavePhase::Verifying => Run::RequiresVerification(wave),
        WavePhase::Composing | WavePhase::OutcomeUnknown => Run::RequiresReconciliation(wave),
        _ => Run::Blocked(wave),
    })
}

/// Idempotent availability for an exact selected input. This is not execution
/// authorization and cannot add a new input to the target. Production arrivals
/// use the retained capture-notice ingress and owner-tick path below.
#[cfg(test)]
pub(crate) fn available(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    contribution: &str,
    now_ms: i64,
) -> Result<(), WaveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let authority = target::authorize(store, owner)?;
    available_under_owner_tick(store, owner, contribution, now_ms, &authority)
}

/// Record an arrival while an enclosing owner tick already holds the response
/// and authority guards. This avoids reacquiring authority below ingress.
pub(crate) fn available_under_owner_tick(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    contribution: &str,
    now_ms: i64,
    _authority: &crate::local_authority::Guard,
) -> Result<(), WaveError> {
    if now_ms < 0 {
        return Err(WaveError::Invalid("negative clock".into()));
    }
    let revision = target::status(store, owner.target())?
        .revision
        .ok_or(TargetError::Missing)?;
    let pinned = target::load_revision(store, &revision)?;
    if !pinned.spec.selected.iter().any(|c| c == contribution) {
        return Err(WaveError::Invalid(
            "availability is outside the authorized selection".into(),
        ));
    }
    store.connection().execute("INSERT OR IGNORE INTO local_wave_arrivals (revision, contribution, first_seen_ms) VALUES (?1, ?2, ?3)", params![revision.as_str(), contribution, now_ms])?;
    Ok(())
}

pub fn load(store: &CollaborationStore, wave: &RecordId) -> Result<Wave, WaveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    type Row = (
        Vec<u8>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        u32,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        i64,
    );
    let row: Row = store.read_connection().query_row(
        "SELECT body, phase, candidate_snapshot, candidate_commit, recipe_object, detail, composition_ms, drift_count, resolution_request_record_id, resolution_request_object, composition_source_record_id, composition_source_object, resolution_result_record_id, resolution_result_object, target, revision, sequence FROM local_waves WHERE wave = ?1", [wave.as_str()],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?,r.get(11)?,r.get(12)?,r.get(13)?,r.get(14)?,r.get(15)?,r.get(16)?)),
    ).optional()?.ok_or(TargetError::Missing)?;
    let record =
        Record::decode(&row.0, &[&SCHEMA]).map_err(|e| WaveError::Invalid(e.to_string()))?;
    if record.id() != *wave || record.canonical_bytes() != row.0 {
        return Err(WaveError::Invalid("wave digest".into()));
    }
    let body: serde_json::Value = serde_json::from_slice(&row.0)?;
    let spec: WaveSpec = serde_json::from_value(body["spec"].clone())?;
    spec.policy.validate()?;
    let pinned = target::load_revision(store, &id(&spec.revision)?)?;
    let unique: std::collections::BTreeSet<_> = spec.selected.iter().collect();
    if spec.target != row.14
        || spec.revision != row.15
        || spec.sequence != row.16
        || spec.sequence <= 0
        || spec.target != pinned.target
        || spec.issuer != pinned.issuer
        || (spec.prior_completion.is_none() && spec.baseline != pinned.spec.baseline)
        || spec.objective_authorization != pinned.spec.objective_authorization
        || spec.selected.is_empty()
        || unique.len() != spec.selected.len()
        || spec.selected.len() > spec.policy.max_group
        || spec
            .selected
            .iter()
            .any(|c| !pinned.spec.selected.contains(c))
        || pinned.spec.composer_profile != composer::PROVISIONAL_TEXT_PROFILE
    {
        return Err(WaveError::Invalid("wave authorization or scope".into()));
    }
    if let Some(key) = &spec.prior_completion {
        let (completion, previous) = accepted_completion(store, &id(key)?, spec.sequence)?;
        let same_revision = completion.revision == spec.revision;
        let baseline_matches = if same_revision {
            completion.source == spec.baseline
        } else {
            completion.source == pinned.spec.baseline && spec.baseline == pinned.spec.baseline
        };
        if completion.target != spec.target
            || !baseline_matches
            || (same_revision
                && previous
                    .selected
                    .iter()
                    .any(|member| !spec.selected.contains(member)))
        {
            return Err(WaveError::Invalid(
                "prior acceptance baseline or cumulative selection".into(),
            ));
        }
    }
    Ok(Wave {
        id: wave.clone(),
        spec,
        phase: WavePhase::parse(&row.1)?,
        candidate_snapshot: row.2.as_deref().map(snapshot).transpose()?,
        candidate_commit: row.3.as_deref().map(CommitOid::parse).transpose()?,
        recipe_object: row.4.as_deref().map(object).transpose()?,
        resolution_request: record_ref(row.8.as_deref(), row.9.as_deref())?,
        composition_source: record_ref(row.10.as_deref(), row.11.as_deref())?,
        resolution_result: record_ref(row.12.as_deref(), row.13.as_deref())?,
        detail: row.5,
        composition_ms: row.6,
        drift_count: row.7,
    })
}

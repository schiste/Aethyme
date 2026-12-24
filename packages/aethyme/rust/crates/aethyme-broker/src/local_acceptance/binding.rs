//! Appointing and loading an acceptance binding.

use super::*;

impl AcceptanceBinding {
    pub fn id(&self) -> &RecordId {
        &self.id
    }

    pub fn spec(&self) -> &BindingSpec {
        &self.spec
    }
}

/// Pin the existing committed policies at the native remote base. Appointment
/// does not publish, merge, unlock review, or grant verifier permission.
#[allow(clippy::too_many_arguments)]
pub fn appoint(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    intent_id: &RecordId,
    route: ProviderRoute,
    base_ref: &str,
    max_observations: u8,
) -> Result<AcceptanceBinding, AcceptanceError> {
    let intent = transport::load(store, intent_id)?;
    check_owner(store, owner, &intent)?;
    transport::route(carrier, &intent)?;
    carrier.check_broker(broker)?;
    carrier.repo.validate_push_destination(base_ref)?;
    if !base_ref.starts_with("refs/heads/") || !(1..=64).contains(&max_observations) {
        return Err(invalid("branch and finite observation allowance"));
    }
    let state = target::status(store, owner.target())?;
    if state.phase != target::Phase::Verifying
        || state.revision.as_ref().map(RecordId::as_str) != Some(intent.spec.revision.as_str())
    {
        return Err(invalid("current verifying revision required"));
    }
    match &route {
        ProviderRoute::GenericGit if base_ref != carrier.destination => {
            return Err(invalid(
                "generic Git requires this exact authorized destination ref",
            ));
        }
        ProviderRoute::Github { pull_request } | ProviderRoute::Mergify { pull_request, .. }
            if *pull_request == 0 || carrier.identity.normalized_host != "github.com" =>
        {
            return Err(invalid("GitHub.com route and exact PR required"));
        }
        ProviderRoute::Mergify { merger, .. } if !token(merger) => {
            return Err(invalid("appointed Mergify actor"));
        }
        _ => {}
    }
    let policy_commit = query_ref(carrier, base_ref)?.ok_or(AcceptanceError::Unavailable)?;
    fetch(broker, carrier, &intent, &policy_commit)?;
    let (config, review, publication, mergify) = policies(carrier, &policy_commit)?;
    if route == ProviderRoute::GenericGit
        && (review.enabled || publication.mode == crate::ShipPublicationMode::ReviewGated)
    {
        return Err(invalid("generic Git cannot satisfy mandatory review"));
    }
    if matches!(route, ProviderRoute::Mergify { .. }) && mergify.is_none() {
        return Err(invalid("committed Mergify policy required"));
    }
    let archive_guard = crate::collaboration_gc::archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &response_guard,
        &authority_guard,
    )?;
    let intent = transport::load(store, intent_id)?;
    check_owner(store, owner, &intent)?;
    let state = target::status(store, owner.target())?;
    let wave = crate::local_wave::load(store, &id(&intent.spec.wave)?)?;
    if state.phase != target::Phase::Verifying
        || state.revision.as_ref().map(RecordId::as_str) != Some(intent.spec.revision.as_str())
        || wave.phase != crate::local_wave::WavePhase::Verifying
        || wave.spec.revision != intent.spec.revision
        || wave.candidate_snapshot.as_ref().map(ToString::to_string)
            != Some(intent.spec.source.clone())
        || wave.candidate_commit.as_ref().map(CommitOid::as_str)
            != Some(intent.spec.commit.as_str())
    {
        return Err(invalid(
            "target or candidate wave changed during policy discovery",
        ));
    }
    let revision_id = id(&intent.spec.revision)?;
    let revision = target::load_revision_under_response(store, &revision_id, &response_guard)?;
    if revision.target != owner.target()
        || revision.issuer != owner.issuer()
        || revision.id != revision_id
    {
        return Err(invalid("current target revision owner"));
    }
    let spec = BindingSpec {
        profile: PROFILE.into(),
        intent: intent_id.to_string(),
        revision: intent.spec.revision,
        epoch: owner.authority_epoch().as_str().into(),
        route,
        base_ref: base_ref.into(),
        policy_commit,
        config_digest: ObjectDigest::of(&config).hex(),
        mergify_digest: mergify.as_ref().map(|b| ObjectDigest::of(b).hex()),
        verifier_policy: revision.spec.acceptance_policy,
        max_observations,
    };
    let record = canonical(&BINDING, &spec)?;
    let object = archive::put_object(store, &record.canonical_bytes())?;
    let config_object = archive::put_object(store, &config)?;
    let mut objects = vec![object, config_object];
    if let Some(bytes) = mergify {
        objects.push(archive::put_object(store, &bytes)?);
    }
    target::retain_artifacts_under_guards(store, &revision_id, &[], &objects, &retention)?;
    store.connection().execute("INSERT OR IGNORE INTO local_acceptance_bindings(id,revision,body,last_receipt) VALUES(?1,?2,?3,NULL)",params![record.id().as_str(),spec.revision,record.canonical_bytes()])?;
    Ok(AcceptanceBinding {
        id: record.id(),
        spec,
    })
}

pub fn load(
    store: &CollaborationStore,
    binding: &RecordId,
) -> Result<AcceptanceBinding, AcceptanceError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let (revision, body): (String, Vec<u8>) = store
        .read_connection()
        .query_row(
            "SELECT revision,body FROM local_acceptance_bindings WHERE id=?1",
            [binding.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(AcceptanceError::Missing)?;
    let record = Record::decode(&body, &[&BINDING]).map_err(|_| invalid("binding record"))?;
    let value: serde_json::Value = serde_json::from_slice(&body)?;
    let spec: BindingSpec = serde_json::from_value(value["spec"].clone())?;
    if record.id() != *binding
        || record.canonical_bytes() != body
        || spec.revision != revision
        || spec.profile != PROFILE
        || !(1..=64).contains(&spec.max_observations)
    {
        return Err(invalid("binding digest or index"));
    }
    Ok(AcceptanceBinding {
        id: binding.clone(),
        spec,
    })
}

//! Retaining composition sources and conflict requests under guards.

use super::*;

pub(super) struct RetentionGuards<'a> {
    pub(super) archive: &'a crate::collaboration_gc::ArchiveUse,
    pub(super) response: &'a crate::collaboration_sensitive::ResponseUse,
    pub(super) authority: &'a crate::local_authority::Guard,
}

pub(super) struct ConflictRequestRetention {
    pub(super) revision: RecordId,
    pub(super) snapshots: Vec<SourceSnapshotId>,
    pub(super) contributions: Vec<RecordId>,
    pub(super) objects: Vec<ObjectDigest>,
}

pub(super) struct ConflictRequestRetentionInput<'a> {
    pub(super) revision: &'a RecordId,
    pub(super) request: &'a resolution::ResolutionRequest,
    pub(super) composition_request: &'a CompositionRequest,
    pub(super) plan: &'a resolution::RecordRef,
    pub(super) source: &'a resolution::RecordRef,
}

pub(super) fn prepare_conflict_request_retention(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    input: ConflictRequestRetentionInput<'_>,
    guards: RetentionGuards<'_>,
) -> Result<ConflictRequestRetention, WaveError> {
    let ConflictRequestRetentionInput {
        revision,
        request,
        composition_request,
        plan,
        source,
    } = input;
    let pinned = target::load_revision_under_response(store, revision, guards.response)?;
    if pinned.target != owner.target() || pinned.issuer != owner.issuer() {
        return Err(WaveError::Stale);
    }
    let _permit = target::ArtifactRetentionPermit::new(
        store,
        owner,
        guards.archive,
        guards.response,
        guards.authority,
    )?;

    let mut snapshots = BTreeMap::new();
    let mut add_snapshot = |snapshot: &SourceSnapshotId| {
        snapshots.insert(snapshot.to_string(), snapshot.clone());
    };
    add_snapshot(&request.baseline().snapshot_id);
    add_snapshot(&request.accumulator().snapshot_id);
    for member in request
        .members()
        .iter()
        .chain(request.decision_members())
        .chain(request.contents())
    {
        add_snapshot(&member.base);
        add_snapshot(&member.result);
    }

    let selected: BTreeSet<&str> = composition_request
        .deliveries
        .iter()
        .map(String::as_str)
        .collect();
    if selected.len() != composition_request.deliveries.len() {
        return Err(WaveError::Invalid(
            "conflict request repeats a selected contribution".into(),
        ));
    }
    let mut catalog = BTreeMap::new();
    for contribution in &composition_request.catalog {
        if catalog
            .insert(contribution.id.as_str(), contribution)
            .is_some()
        {
            return Err(WaveError::Invalid(
                "conflict request catalog repeats a contribution".into(),
            ));
        }
    }
    let mut contributions = BTreeMap::new();
    for contribution_id in selected {
        let contribution = catalog.get(contribution_id).ok_or_else(|| {
            WaveError::Invalid("conflict request selection is missing from its catalog".into())
        })?;
        let lineage = contribution
            .lineage
            .as_ref()
            .ok_or_else(|| WaveError::Invalid("conflict request lineage is missing".into()))?;
        let retained =
            archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
        add_snapshot(&retained.base.snapshot_id);
        add_snapshot(&retained.result.snapshot_id);
        contributions.insert(lineage.to_string(), lineage.clone());
    }

    let mut objects = BTreeMap::new();
    for object in [request.record().object, plan.object, source.object] {
        objects.insert(object.hex(), object);
    }
    for snapshot in snapshots.values() {
        if archive::retained(store, snapshot)?.is_none() {
            return Err(TargetError::Missing.into());
        }
    }
    for object in objects.values() {
        archive::read_object(store, object)?;
    }

    Ok(ConflictRequestRetention {
        revision: revision.clone(),
        snapshots: snapshots.into_values().collect(),
        contributions: contributions.into_values().collect(),
        objects: objects.into_values().collect(),
    })
}

pub(super) fn retain_composition_source(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    revision: &RecordId,
    reference: &resolution::RecordRef,
    source: &CompositionSource,
    pinned: &target::TargetRevision,
    guards: RetentionGuards<'_>,
) -> Result<(), WaveError> {
    let candidate = source
        .composition
        .outcome
        .candidate()
        .ok_or_else(|| WaveError::Invalid("composition source has no candidate".into()))?;
    let recipe = source
        .composition
        .recipe
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("composition source has no recipe".into()))?;
    let recipe_record = composer::read_recipe(store, recipe)?;
    let recipe_json: serde_json::Value = serde_json::from_slice(&recipe_record.canonical_bytes())?;
    let baseline = snapshot(
        recipe_json["baseline"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe baseline".into()))?,
    )?;
    let mut snapshots = std::collections::BTreeMap::new();
    snapshots.insert(candidate.subject.to_string(), candidate.subject.clone());
    snapshots.insert(baseline.to_string(), baseline);
    if !source.request.accepted.is_empty() {
        let accepted_baseline = snapshot(&pinned.spec.baseline)?;
        let retained = archive::retained(store, &accepted_baseline)?.ok_or(TargetError::Missing)?;
        if !source.request.accepted.contains(&retained.commit) {
            return Err(WaveError::Invalid(
                "composition source accepted history is not rooted in this revision".into(),
            ));
        }
        snapshots.insert(accepted_baseline.to_string(), accepted_baseline);
    }
    for input in &candidate.inputs {
        for snapshot in [&input.base_snapshot, &input.result_snapshot]
            .into_iter()
            .flatten()
        {
            snapshots.insert(snapshot.to_string(), snapshot.clone());
        }
    }
    for contribution in source
        .request
        .catalog
        .iter()
        .filter(|item| source.request.deliveries.contains(&item.id))
    {
        let lineage = contribution
            .lineage
            .as_ref()
            .ok_or_else(|| WaveError::Invalid("composition source lineage is missing".into()))?;
        let retained =
            archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
        snapshots.insert(
            retained.base.snapshot_id.to_string(),
            retained.base.snapshot_id,
        );
        snapshots.insert(
            retained.result.snapshot_id.to_string(),
            retained.result.snapshot_id,
        );
    }
    let snapshots = snapshots.into_values().collect::<Vec<_>>();
    let objects = [reference.object, recipe.object];
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        guards.archive,
        guards.response,
        guards.authority,
    )?;
    target::retain_artifacts_under_guards(store, revision, &snapshots, &objects, &retention)?;
    Ok(())
}

pub(super) fn validate_composition_source_roots(
    store: &CollaborationStore,
    wave: &Wave,
    pinned: &target::TargetRevision,
    source: &CompositionSource,
) -> Result<(), WaveError> {
    let revision = wave.spec.revision.as_str();
    let require_root = |kind: &str, reference: &str| -> Result<(), WaveError> {
        let rooted: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM local_target_roots WHERE revision=?1 AND kind=?2 AND reference=?3)",
            params![revision, kind, reference],
            |row| row.get(0),
        )?;
        if !rooted {
            return Err(WaveError::Invalid(format!(
                "composition source {kind} {reference} is not retained by its revision"
            )));
        }
        Ok(())
    };
    let candidate = source
        .composition
        .outcome
        .candidate()
        .ok_or_else(|| WaveError::Invalid("composition source has no candidate".into()))?;
    let recipe = source
        .composition
        .recipe
        .as_ref()
        .ok_or_else(|| WaveError::Invalid("composition source has no recipe".into()))?;
    require_root("object", &source.record.object.hex())?;
    require_root("object", &recipe.object.hex())?;
    require_root("snapshot", candidate.subject.as_str())?;

    let recipe_record = composer::read_recipe(store, recipe)?;
    let recipe_json: serde_json::Value = serde_json::from_slice(&recipe_record.canonical_bytes())?;
    let baseline = snapshot(
        recipe_json["baseline"]
            .as_str()
            .ok_or_else(|| WaveError::Invalid("composition recipe baseline".into()))?,
    )?;
    require_root("snapshot", baseline.as_str())?;
    for input in &candidate.inputs {
        for input_snapshot in [&input.base_snapshot, &input.result_snapshot]
            .into_iter()
            .flatten()
        {
            require_root("snapshot", input_snapshot.as_str())?;
        }
    }
    if !source.request.accepted.is_empty() {
        let accepted_baseline = snapshot(&pinned.spec.baseline)?;
        let retained = archive::retained(store, &accepted_baseline)?.ok_or(TargetError::Missing)?;
        if !source.request.accepted.contains(&retained.commit) {
            return Err(WaveError::Invalid(
                "composition source accepted history is not rooted in this revision".into(),
            ));
        }
        require_root("snapshot", accepted_baseline.as_str())?;
    }
    for contribution in source
        .request
        .catalog
        .iter()
        .filter(|item| source.request.deliveries.contains(&item.id))
    {
        let lineage = contribution
            .lineage
            .as_ref()
            .ok_or_else(|| WaveError::Invalid("composition source lineage is missing".into()))?;
        let retained =
            archive::retained_contribution(store, lineage)?.ok_or(TargetError::Missing)?;
        require_root("snapshot", retained.base.snapshot_id.as_str())?;
        require_root("snapshot", retained.result.snapshot_id.as_str())?;
    }
    Ok(())
}

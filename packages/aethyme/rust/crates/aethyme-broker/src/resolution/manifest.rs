//! The manifest of one composition.

use super::*;

/// One input as the archive retains it. `lineage` is `None` for a
/// contribution known by name only; then nothing else is known either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputRef {
    pub id: String,
    pub lineage: Option<RecordId>,
    pub base: Option<SourceSnapshotId>,
    pub result: Option<SourceSnapshotId>,
}

/// The manifest of one composition.
#[derive(Debug, Clone)]
pub struct CandidateManifest {
    pub record: RecordRef,
    /// The outcome code: `candidate`, `conflict`, a refusal code, ...
    pub outcome: String,
    /// Only a candidate has one.
    pub subject: Option<SourceSnapshotId>,
    pub inputs: Vec<InputRef>,
    /// True for every candidate: composing is not verifying.
    pub requires_verification: bool,
}

/// Write the manifest of `composition`, which `request` produced in `repo`.
/// Refuses a composition that does not match `request`. `resolutions` are
/// requests already raised for it; they and any conflicts are its
/// unresolved decisions.
pub fn write_manifest(
    store: &CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    composition: &Composition,
    resolutions: &[&ResolutionRequest],
) -> Result<CandidateManifest, ResolutionError> {
    // A candidate's profile is its recipe's. Nothing else has a recipe, and
    // the provisional text profile is the only one a composer runs.
    let profile = validate(store, request, composition)?
        .unwrap_or_else(|| composer::PROVISIONAL_TEXT_PROFILE.to_string());
    let mut seen = BTreeSet::new();
    let mut inputs = Vec::new();
    for id in &request.deliveries {
        if !seen.insert(id.as_str()) {
            continue;
        }
        let lineage = request
            .catalog
            .iter()
            .find(|spec| spec.id == *id)
            .and_then(|spec| spec.lineage.clone());
        let retained = match &lineage {
            Some(lineage) => collaboration_archive::retained_contribution(store, lineage)?,
            None => None,
        };
        inputs.push(InputRef {
            id: id.clone(),
            lineage,
            base: retained.as_ref().map(|r| r.base.snapshot_id.clone()),
            result: retained.as_ref().map(|r| r.result.snapshot_id.clone()),
        });
    }
    let mut unresolved: Vec<Value> = Vec::new();
    if let CompositionOutcome::Conflict { conflicts, .. } = &composition.outcome {
        for conflict in conflicts {
            unresolved.push(object(vec![
                ("kind", text("conflict")),
                ("path", text(&conflict.path)),
                ("reason", text(conflict.reason.code())),
                ("input", text(conflict.input.as_str())),
            ]));
        }
    }
    for resolution in resolutions {
        unresolved.push(object(vec![
            ("kind", text("resolution_request")),
            ("record", text(resolution.record().id.as_str())),
        ]));
    }
    let candidate = composition.outcome.candidate();
    let mut members = vec![
        ("schema", text(CANDIDATE_MANIFEST_SCHEMA_NAME)),
        ("outcome", text(composition.outcome.code())),
        ("profile", text(&profile)),
        ("baseline_commit", text(request.baseline.as_str())),
        (
            "inputs",
            Value::Array(inputs.iter().map(input_value).collect()),
        ),
        (
            "order",
            Value::Array(composition.order.iter().map(|id| text(id)).collect()),
        ),
        ("requires_verification", Value::Bool(candidate.is_some())),
        ("unresolved", Value::Array(unresolved)),
    ];
    // The baseline is named exactly, or the reason it could not be is.
    match collaboration_archive::snapshot_of_commit(repo, &request.baseline) {
        Ok(snapshot) => members.push(("baseline", text(snapshot.id().as_str()))),
        Err(error) => members.push(("baseline_unreadable", text(error.code()))),
    }
    if let Some(recipe) = &composition.recipe {
        members.push(("recipe", text(recipe.id.as_str())));
    }
    if let Some(candidate) = candidate {
        members.push(("subject", text(candidate.subject.as_str())));
        members.push(("candidate_commit", text(candidate.commit.as_str())));
        members.push(("mode", text(candidate.mode.code())));
    }
    match &composition.outcome {
        CompositionOutcome::Refused { detail, .. }
        | CompositionOutcome::Unsupported { detail, .. } => {
            members.push(("detail", text(detail)));
        }
        _ => {}
    }
    let record = store_record(store, &CANDIDATE_MANIFEST_SCHEMA, members)?;
    Ok(CandidateManifest {
        record,
        outcome: composition.outcome.code().to_string(),
        subject: candidate.map(|candidate| candidate.subject.clone()),
        inputs,
        requires_verification: candidate.is_some(),
    })
}

fn input_value(input: &InputRef) -> Value {
    let mut members = vec![("id", text(&input.id))];
    if let Some(lineage) = &input.lineage {
        members.push(("lineage", text(lineage.as_str())));
    }
    if let Some(base) = &input.base {
        members.push(("base", text(base.as_str())));
    }
    if let Some(result) = &input.result {
        members.push(("result", text(result.as_str())));
    }
    object(members)
}

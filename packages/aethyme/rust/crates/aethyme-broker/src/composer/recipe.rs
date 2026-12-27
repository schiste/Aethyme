//! Writing and reading the composition recipe.

use super::*;

pub(super) fn recipe_record(
    candidate: &Candidate,
    plan: &Plan,
    request: &CompositionRequest,
    inputs: CompositionInputs<'_>,
    usage: BudgetUsage,
    profile: &MergeProfile<'_>,
) -> Result<(Vec<u8>, RecordId), ComposeError> {
    let engine_version = git_version()?;
    let order = plan
        .steps
        .iter()
        .map(|step| {
            recipe_order_entry(
                &step.spec.id,
                step.retained.lineage_record_id.as_str(),
                step.retained.base.snapshot_id.as_str(),
                step.retained.result.snapshot_id.as_str(),
                inputs
                    .revision_bindings
                    .and_then(|bindings| bindings.get(&step.spec.id))
                    .map(RecordId::as_str),
            )
        })
        .collect();
    let budget = |contributions: usize, paths: usize, bytes: u64, merges: usize| {
        object(vec![
            ("contributions", integer(contributions)),
            ("paths", integer(paths)),
            ("bytes", text(&bytes.to_string())),
            ("merges", integer(merges)),
        ])
    };
    let limits = request.budget;
    let mut members = vec![
        ("schema", text(COMPOSITION_RECIPE_SCHEMA_NAME)),
        ("profile", text(profile.name())),
        (
            "engine",
            if let Some(engine) = profile.engine {
                object(vec![
                    ("name", text("mergiraf")),
                    ("version", text(structural::MERGIRAF_VERSION)),
                    ("sha256", text(engine.sha256())),
                    ("grammar", text("html")),
                    ("license", text("GPL-3.0-only; external executable")),
                    ("wall_ms", integer(5000)),
                    ("structural_timeout_ms", integer(2000)),
                    ("max_input_bytes", integer(4 * 1024 * 1024)),
                    ("max_stream_bytes", integer(8 * 1024 * 1024)),
                    ("text_merges", integer(profile.text_merges)),
                    (
                        "observations",
                        Value::Array(
                            profile
                                .observations
                                .iter()
                                .map(merge_observation_record)
                                .collect(),
                        ),
                    ),
                    ("text_fallback_version", text(&engine_version)),
                ])
            } else {
                object(vec![
                    ("name", text("git merge-file")),
                    ("version", text(&engine_version)),
                    ("diff", text(DIFF_ENGINE)),
                    ("move_window", integer(MOVE_WINDOW)),
                ])
            },
        ),
        ("baseline", text(plan.baseline.snapshot_id.as_str())),
        ("baseline_commit", text(plan.baseline.commit.as_str())),
        ("candidate", text(candidate.subject.as_str())),
        ("candidate_commit", text(candidate.commit.as_str())),
        ("order", Value::Array(order)),
        ("deliveries", integer(inputs.deliveries.len())),
        (
            "budget",
            object(vec![
                (
                    "limits",
                    budget(
                        limits.max_contributions,
                        limits.max_paths,
                        limits.max_bytes,
                        limits.max_merges,
                    ),
                ),
                (
                    "used",
                    budget(usage.contributions, usage.paths, usage.bytes, usage.merges),
                ),
            ]),
        ),
    ];
    if let Some(accepted) = &profile.accepted_baseline {
        members.push((
            "accepted_baseline",
            object(vec![
                ("completion", text(accepted.completion.as_str())),
                (
                    "members",
                    Value::Array(accepted.members.iter().map(|s| text(s)).collect()),
                ),
            ]),
        ));
    }
    if let Some(seed) = inputs.seeded_conflict {
        members.push(("seeded_conflict", seeded_conflict_record(seed)));
    }
    if profile.accepted_baseline.is_some() || inputs.seeded_conflict.is_some() {
        members.push((
            "requires",
            Value::Array(
                COMPOSITION_RECIPE_SCHEMA
                    .required_capabilities(members.iter().map(|(key, _)| *key))
                    .iter()
                    .map(|s| text(s))
                    .collect(),
            ),
        ));
    }
    if let Some(subtraction) = inputs.recomposition {
        members.push((
            "recomposition",
            object(vec![
                ("from", text(&subtraction.from)),
                (
                    "remove",
                    Value::Array(subtraction.remove.iter().map(|id| text(id)).collect()),
                ),
                (
                    "keep",
                    Value::Array(subtraction.keep.iter().map(|id| text(id)).collect()),
                ),
            ]),
        ));
    }
    let bytes = object(members).to_canonical_bytes();
    let id = Record::decode(&bytes, &[&COMPOSITION_RECIPE_SCHEMA])
        .map_err(|error| ComposeError::InvalidRequest(format!("recipe record: {error}")))?
        .id();
    Ok((bytes, id))
}

pub(super) fn recipe_order_entry(
    contribution: &str,
    lineage: &str,
    base: &str,
    result: &str,
    revision: Option<&str>,
) -> Value {
    let mut fields = vec![
        ("id", text(contribution)),
        ("lineage", text(lineage)),
        ("base", text(base)),
        ("result", text(result)),
    ];
    if let Some(revision) = revision {
        fields.push(("revision", text(revision)));
    }
    object(fields)
}

/// Read a recipe back from the archive.
pub fn read_recipe(store: &CollaborationStore, recipe: &RecipeRef) -> Result<Record, ComposeError> {
    let bytes = collaboration_archive::read_object(store, &recipe.object)?;
    let record = Record::decode(&bytes, &[&COMPOSITION_RECIPE_SCHEMA])
        .map_err(|error| ComposeError::InvalidRequest(format!("recipe record: {error}")))?;
    if record.id() != recipe.id {
        return Err(ComposeError::Archive(ArchiveError::CorruptObject {
            digest: recipe.object.hex(),
        }));
    }
    Ok(record)
}

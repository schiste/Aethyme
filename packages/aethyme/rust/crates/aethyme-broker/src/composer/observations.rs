//! The records of merge observations and seeded conflicts.

use super::*;

pub(super) fn merge_observation_record(observation: &MergeObservation) -> Value {
    object(vec![
        ("path", text(&observation.path)),
        (
            "method",
            text(match observation.method {
                MergeMethod::LineBased => "line_based",
                MergeMethod::StructuredResolution => "structured_resolution",
                MergeMethod::FullyStructured => "fully_structured",
                MergeMethod::Unknown => "unknown",
            }),
        ),
        ("timed_fallback", Value::Bool(observation.timed_fallback)),
        (
            "exit_code",
            text(
                &observation
                    .exit_code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "unknown".into()),
            ),
        ),
        ("base_sha256", text(&observation.base_sha256)),
        ("current_sha256", text(&observation.current_sha256)),
        ("result_sha256", text(&observation.result_sha256)),
        ("output_sha256", text(&observation.output_sha256)),
    ])
}

pub(super) fn seeded_conflict_record(seed: &SeededConflict<'_>) -> Value {
    expected_seeded_conflict_metadata(
        seed.binding,
        seed.result,
        &seed.synthesis.request,
        &seed.synthesis.candidate,
        &seed.synthesis.input_manifest.sha256,
    )
}

/// Reconstruct the exact immutable seeded-conflict recipe value from its
/// strict resolver request, group candidate, and frozen source references.
/// The caller is responsible for validating those records before comparison.
pub(crate) fn expected_seeded_conflict_metadata(
    binding: &crate::local_wave::CurrentConflictRequestBinding,
    result: &crate::resolution::RecordRef,
    request: &crate::resolution::ResolutionRequest,
    candidate: &Candidate,
    manifest_sha256: &str,
) -> Value {
    let reference = |record: &crate::resolution::RecordRef| {
        object(vec![
            ("record_id", text(record.id.as_str())),
            ("object_sha256", text(&record.object.hex())),
        ])
    };
    let payload = &binding.plan_payload;
    let prefix_len = request.contents().len() + 1;
    let decision_members = request
        .decision_members()
        .iter()
        .map(|member| {
            object(vec![
                ("id", text(&member.id)),
                ("lineage", text(member.lineage.as_str())),
                ("base_snapshot", text(member.base.as_str())),
                ("result_snapshot", text(member.result.as_str())),
                ("base_commit", text(member.base_commit.as_str())),
                ("result_commit", text(member.result_commit.as_str())),
            ])
        })
        .collect();
    let full_order = payload
        .order
        .iter()
        .map(|item| {
            let mut fields = vec![
                ("id", text(&item.id)),
                ("lineage", text(&item.lineage)),
                ("base_snapshot", text(&item.base_snapshot)),
                ("result_snapshot", text(&item.result_snapshot)),
                ("base_commit", text(&item.base_commit)),
                ("result_commit", text(&item.result_commit)),
            ];
            if let Some(revision) = &item.revision {
                fields.push(("revision", text(revision)));
            }
            object(fields)
        })
        .collect();
    object(vec![
        ("schema", text(SEEDED_CONFLICT_RECIPE_SCHEMA_NAME)),
        ("version", integer(1)),
        ("trust", text("unverified")),
        ("resolution_request", reference(&binding.request)),
        ("composition_source", reference(&binding.source)),
        ("composition_plan", reference(&binding.plan)),
        ("resolution_result", reference(result)),
        ("input_manifest_sha256", text(manifest_sha256)),
        (
            "seed_candidate",
            object(vec![
                ("subject", text(candidate.subject.as_str())),
                ("tree", text(&candidate.tree)),
                ("commit", text(candidate.commit.as_str())),
            ]),
        ),
        ("prefix_len", integer(prefix_len)),
        (
            "selected",
            Value::Array(payload.selected.iter().map(|id| text(id)).collect()),
        ),
        ("order", Value::Array(full_order)),
        (
            "suffix",
            Value::Array(
                payload
                    .order
                    .iter()
                    .skip(prefix_len)
                    .map(|item| text(&item.id))
                    .collect(),
            ),
        ),
        ("decision_members", Value::Array(decision_members)),
        (
            "profile_pins",
            object(vec![
                ("profile", text(&payload.profile)),
                ("engine", text(&payload.engine.engine)),
                ("version", text(&payload.engine.version)),
                ("diff", text(&payload.engine.diff)),
                ("move_window", integer(payload.engine.move_window)),
            ]),
        ),
    ])
}

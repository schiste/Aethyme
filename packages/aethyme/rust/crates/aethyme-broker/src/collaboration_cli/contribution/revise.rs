//! Revising a contribution.

use super::*;

pub(in super::super) fn revise(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    revise_with_root(main_root, rest, None)
}

pub(super) fn revise_with_root(
    main_root: &Path,
    rest: &[&str],
    explicit_root: Option<&CollaborationRoot>,
) -> Result<Output, Failure> {
    let parsed = parse_args(rest)?;
    let file_operations = parsed
        .file_operations
        .map(parse_file_operations)
        .transpose()?;
    let brief = parsed.brief_file.map(read_brief).transpose()?;

    let enabled = super::super::require_enabled(main_root)?;
    let mut store = if let Some(root) = explicit_root {
        CollaborationStore::open(root, &enabled.project, &[])
            .map_err(|error| Failure::domain(error.code(), error.to_string()))?
    } else {
        super::super::open(main_root)?
    };
    let binding = identity_store::resolve_approved_project_binding(&store)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?
        .ok_or_else(|| {
            Failure::refused(
                "project_unbound",
                "this local collaboration store has no explicitly approved project descriptor binding",
                "run aethyme collab project bind --confirm <descriptor-record-id> after committing the reviewed descriptor pointer",
            )
        })?;

    let revision = identity_store::revise_contribution_for_operation(
        &mut store,
        &binding,
        ContributionRevisionRequest {
            operation_id: &parsed.operation_id,
            file_operations: file_operations.as_deref(),
            brief: brief.as_ref(),
            depends_on: parsed.depends_on.as_deref(),
        },
    )
    .map_err(|error| Failure::domain(error.code(), error.to_string()))?;

    let brief_record_id = revision
        .revision()
        .brief()
        .map(|reference| reference.record_id.as_str());
    let value = json!({
        "schema": SCHEMA,
        "project_id": binding.project_id().as_str(),
        "descriptor_record_id": binding.descriptor_record_id().as_str(),
        "operation_id": parsed.operation_id.as_str(),
        "contribution_id": revision.revision().contribution_id().as_str(),
        "capture_record_id": revision.capture_lineage().as_str(),
        "revision_record_id": revision.record_id().as_str(),
        "revision_object_sha256": revision.object_digest().hex(),
        "base_snapshot": revision.revision().base().as_str(),
        "result_snapshot": revision.revision().result().as_str(),
        "brief_record_id": brief_record_id,
        "depends_on": revision.revision().depends_on().iter().map(RecordId::as_str).collect::<Vec<_>>(),
        "source_change_count": revision.revision().source_changes().len(),
        "identity_proof_revision_ids": revision.identity_proof_revision_ids().iter().map(RecordId::as_str).collect::<Vec<_>>(),
    });
    let text = format!(
        "revision {} for contribution {}\noperation {}\ncapture {}\nbase {}\nresult {}\nbrief {}\n",
        revision.record_id().as_str(),
        revision.revision().contribution_id().as_str(),
        parsed.operation_id.as_str(),
        revision.capture_lineage().as_str(),
        revision.revision().base().as_str(),
        revision.revision().result().as_str(),
        brief_record_id.unwrap_or("none"),
    );
    Ok((value, text))
}

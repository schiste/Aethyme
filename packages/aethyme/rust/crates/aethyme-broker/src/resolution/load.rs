//! Rebuilding a recorded request.

use super::*;

/// Rebuild the request recorded at `record` from the archive alone: every
/// contribution it names is re-read and must match, and the decision,
/// scope and protection are recomputed and must equal what was recorded.
pub fn load_request(
    store: &mut CollaborationStore,
    repo: &Path,
    record: &RecordRef,
) -> Result<ResolutionRequest, ResolutionError> {
    let bytes = collaboration_archive::read_object(store, &record.object)?;
    load_request_from_bytes(store, Some(repo), record, &bytes)
}

pub(crate) fn load_request_bounded(
    store: &mut CollaborationStore,
    repo: &Path,
    record: &RecordRef,
    max_bytes: usize,
) -> Result<ResolutionRequest, ResolutionError> {
    let bytes = collaboration_archive::read_object_bounded(store, &record.object, max_bytes)?;
    load_request_from_bytes(store, Some(repo), record, &bytes)
}

pub(super) fn member_value(member: &GroupMember) -> Value {
    object(vec![
        ("id", text(&member.id)),
        ("lineage", text(member.lineage.as_str())),
        ("base", text(member.base.as_str())),
        ("result", text(member.result.as_str())),
    ])
}

/// The retained members of `order`, read from the archive, not the caller.
pub(super) fn members_of(
    store: &CollaborationStore,
    request: &CompositionRequest,
    order: &[String],
) -> Result<Vec<GroupMember>, ResolutionError> {
    let mut members = Vec::with_capacity(order.len());
    for id in order {
        let lineage = request
            .catalog
            .iter()
            .find(|spec| spec.id == *id)
            .and_then(|spec| spec.lineage.clone())
            .ok_or_else(|| invalid(format!("{id} has no lineage record")))?;
        let retained = collaboration_archive::retained_contribution(store, &lineage)?
            .ok_or_else(|| invalid(format!("{id} is not retained")))?;
        members.push(GroupMember {
            id: id.clone(),
            lineage,
            base: retained.base.snapshot_id,
            result: retained.result.snapshot_id,
            base_commit: retained.base.commit,
            result_commit: retained.result.commit,
        });
    }
    Ok(members)
}

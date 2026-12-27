//! Counting the typed approvals recorded on this host.

use super::*;

/// Count the owner's typed approvals recorded on this host.
pub(in super::super) fn written(
    repo: &GitRepo,
    base: &store::Snapshot,
    tree: &store::Snapshot,
    context: &mut policy::Context,
) -> Result<(), BrokerOpError> {
    let _span = crate::phase_telemetry::span("knowledge_written_approvals");
    let common = repo.git_common_dir()?;
    let ids = aethyme_engine::knowledge_service::written::approved(&common, base, tree).map_err(
        |_| BrokerOpError::GraphImpactInvalid {
            reason: "unreadable knowledge approvals".into(),
        },
    )?;
    context.human_authorities.insert("owner".into());
    for id in ids {
        context
            .approvals
            .insert((context.subject.clone(), id, "owner".into()));
    }
    Ok(())
}

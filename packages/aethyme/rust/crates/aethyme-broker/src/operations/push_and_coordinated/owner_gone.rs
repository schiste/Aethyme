//! Proving an operation's owner is gone.

use super::*;

/// Whether the provider process an operation recorded (`provider_process`)
/// and its process group are proven gone. An operation that recorded none,
/// or an identity that cannot be checked, proves nothing.
pub(super) fn recorded_provider_gone(details: &serde_json::Value) -> bool {
    details
        .get("provider_process")
        .and_then(|value| {
            serde_json::from_value::<crate::file_lock::artifact_use::ProcessStartIdentity>(
                value.clone(),
            )
            .ok()
        })
        .is_some_and(|process| {
            crate::file_lock::artifact_use::process_and_group_proven_gone(&process)
        })
}

/// Whether an operation still marked `running` was left behind: its owner
/// (the broker process that carried it out) is proven gone, and so is the
/// provider process it recorded, when it recorded one. Proves nothing about
/// the operation's outcome: a remote write left this way stays `running`
/// for `operations reconcile`. An unreadable provider identity, or a pid
/// that still exists (including a reused one), is not proof.
pub(crate) fn running_operation_orphaned(operation: &CoordinatedOperation) -> bool {
    if operation.status != OperationStatus::Running || operation.finished_at.is_some() {
        return false;
    }
    operation_owner_proven_gone(operation)
}

/// Whether the broker process that owns `operation` (its recorded pid) is
/// proven gone, and so is the provider process it recorded, when it recorded
/// one. A pid that cannot be probed, or that still exists (including a reused
/// one), is not proof: the owner may be a live command waiting on a lock.
pub(crate) fn operation_owner_proven_gone(operation: &CoordinatedOperation) -> bool {
    if !process_is_gone(operation.pid) {
        return false;
    }
    let details = operation
        .details_json
        .as_deref()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .unwrap_or_else(|| json!({}));
    details.get("provider_process").is_none() || recorded_provider_gone(&details)
}

//! Which recovery step the files on disk call for.

use super::*;

/// Classify the only crash states that may be resumed automatically.
/// Callers must obtain all three identities with no-follow opens while holding
/// the repository's preparation-cache lease. `fresh_store_is_empty` must be
/// established with a bounded descriptor-relative check.
pub(super) fn classify_recovery(
    debt: &RotationDebt,
    current_store: Option<&DirectoryIdentity>,
    retired_store: Option<&DirectoryIdentity>,
    fresh_store_is_empty: bool,
) -> RecoveryStep {
    let original_at_current =
        current_store.is_some_and(|identity| identity.same_directory(&debt.original_store));
    let original_at_retired =
        retired_store.is_some_and(|identity| identity.same_directory(&debt.original_store));
    let current_is_same_volume =
        current_store.is_none_or(|identity| identity.same_filesystem(&debt.cache_root));
    let retired_is_same_volume =
        retired_store.is_none_or(|identity| identity.same_filesystem(&debt.cache_root));

    if !current_is_same_volume || !retired_is_same_volume {
        return RecoveryStep::Conflict;
    }
    match (
        original_at_current,
        original_at_retired,
        current_store,
        retired_store,
    ) {
        (true, false, Some(_), None) => RecoveryStep::RenameOriginalStore,
        (false, true, None, Some(_)) => RecoveryStep::RemoveRetiredStore,
        (false, false, None, None) => RecoveryStep::CreateFreshStore,
        (false, false, Some(current), None)
            if fresh_store_is_empty && !current.same_directory(&debt.original_store) =>
        {
            RecoveryStep::ClearCompletedDebt
        }
        _ => RecoveryStep::Conflict,
    }
}

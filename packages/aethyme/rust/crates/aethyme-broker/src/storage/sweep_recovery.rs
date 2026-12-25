//! The recovery-only entry points of the sweep.

use super::*;

/// Recover independently witnessed cache-rotation work without treating the
/// caller's repository roots as a complete consumer inventory for the cache
/// namespaces. Root-plan or binding-discovery failure leaves known bindings
/// usable for recovery, but keeps the aggregate result incomplete.
pub(crate) fn recover_preparation_caches_for_bindings(
    bindings: &[crate::broker::PreparationCacheRootBinding],
    resource_db_path: &Path,
    deadline: std::time::Instant,
    bindings_fully_enumerated: bool,
) -> PreparationCacheSweepReport {
    if check_preparation_sweep_deadline(deadline).is_err() {
        return PreparationCacheSweepReport::incomplete_empty();
    }
    let mut total = PreparationCacheSweepReport::complete_empty();
    if bindings.is_empty() {
        total.complete = false;
        total.coverage_deferral =
            Some(PreparationCacheCoverageDeferral::CacheBindingsNotFullyEnumerated);
        return total;
    }
    for binding in bindings {
        if check_preparation_sweep_deadline(deadline).is_err() {
            total.complete = false;
            break;
        }
        if binding.validate().is_err() {
            total.complete = false;
            continue;
        }
        let reason = if binding
            .root_guard
            .as_ref()
            .is_some_and(|guard| guard.placement_root.is_some())
        {
            PreparationCacheCoverageDeferral::WorktreeVolumeConsumersNotProven
        } else if binding.instance_nonce.is_some() {
            PreparationCacheCoverageDeferral::ExplicitRootConsumersNotEnumerated
        } else {
            PreparationCacheCoverageDeferral::HostConsumersNotEnumerated
        };
        let report = sweep_preparation_cache_recovery_only(
            &binding.path,
            binding.identity.as_deref(),
            Some(binding),
            resource_db_path,
            deadline,
            reason,
        );
        total.entries_removed = total.entries_removed.saturating_add(report.entries_removed);
        total.bytes_reclaimed = total.bytes_reclaimed.saturating_add(report.bytes_reclaimed);
        total.filesystem_entries_reclaimed = total
            .filesystem_entries_reclaimed
            .saturating_add(report.filesystem_entries_reclaimed);
        total.complete &= report.complete;
        if total.coverage_deferral.is_none() {
            total.coverage_deferral = report.coverage_deferral;
        }
    }
    if !bindings_fully_enumerated {
        total.complete = false;
        total.coverage_deferral =
            Some(PreparationCacheCoverageDeferral::CacheBindingsNotFullyEnumerated);
    }
    total
}

fn sweep_preparation_cache_recovery_only(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    resource_db_path: &Path,
    deadline: std::time::Instant,
    reason: PreparationCacheCoverageDeferral,
) -> PreparationCacheSweepReport {
    sweep_preparation_cache_with_coverage_and_observer(
        cache_root,
        expected_root_identity,
        root_binding,
        resource_db_path,
        deadline,
        (Some(reason), |_| {
            Err(StorageError::Unavailable {
                reason: "consumer inventory is incomplete".into(),
            })
        }),
        &mut || Ok(()),
    )
}

//! Who holds a coordination lock.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct LockHolderInfo {
    pub(super) description: String,
    pub(super) operation_id: Option<i64>,
    pub(super) session_id: Option<i64>,
    pub(super) pid: Option<i64>,
    pub(super) scope: Option<String>,
    pub(super) started_at: Option<i64>,
    /// What an unjournaled holder said it is doing (its holder record's
    /// `phase`); a journaled operation reports its phase through liveness.
    pub(super) phase: Option<String>,
}

/// Describe a known matching running operation, or report that the holder
/// cannot be identified in this repository journal (for example, another alias).
#[cfg(test)]
pub(super) fn lock_holder_info(store: &mut crate::BrokerStore, repository: &str) -> LockHolderInfo {
    lock_holder_info_for_scope(store, repository, None, false)
}

pub(super) fn lock_holder_info_for_scope(
    store: &mut crate::BrokerStore,
    repository: &str,
    requested_scope: Option<&str>,
    wide_only: bool,
) -> LockHolderInfo {
    lock_holder_info_for_domain(store, repository, requested_scope, wide_only, None)
}

pub(super) fn lock_holder_info_for_domain(
    store: &mut crate::BrokerStore,
    repository: &str,
    requested_scope: Option<&str>,
    wide_only: bool,
    provider: Option<OperationProvider>,
) -> LockHolderInfo {
    let now = unix_now_ms();
    let running = store
        .unresolved_coordinated_operations(repository)
        .ok()
        .and_then(|operations| {
            operations.into_iter().find(|operation| {
                let scope = stored_resource_scope(operation);
                operation.status == OperationStatus::Running
                    && operation.effect != OperationEffect::Read
                    && provider.is_none_or(|provider| operation.provider == provider)
                    && if wide_only {
                        scope.is_none()
                    } else {
                        git_scopes::scopes_conflict(
                            operation.provider,
                            scope.as_deref(),
                            requested_scope,
                        )
                    }
            })
        });
    match running {
        Some(operation) => LockHolderInfo {
            description: format!(
                "operation {} (session {}, {} {}) has held it for {}; {}",
                operation.id,
                operation.session_id,
                operation.provider.as_str(),
                operation.scope,
                humanize_duration(now.saturating_sub(operation.created_at).max(0) as u64 / 1_000),
                operation_liveness_summary(&operation),
            ),
            operation_id: Some(operation.id),
            session_id: Some(operation.session_id),
            pid: Some(operation.pid),
            scope: Some(operation.scope),
            started_at: Some(operation.created_at),
            phase: None,
        },
        None => unidentified_lock_holder(),
    }
}

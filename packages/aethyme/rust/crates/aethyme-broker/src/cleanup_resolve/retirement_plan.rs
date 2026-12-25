//! Plans for retirement, with a context and limits.

use super::*;

impl Broker {
    pub(crate) fn cleanup_resolve_retirement_plan_with_context(
        &self,
        session_id: i64,
        allow_adopted: bool,
        context: &CleanupResolveRetirementContext,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        let _git_deadline = context.deadline.map(crate::git::limit_git_until);
        self.cleanup_resolve_plan_with_limits_and_eligibility(
            session_id,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            true,
            allow_adopted,
            true,
            None,
            Some(context),
        )
    }

    pub(crate) fn cleanup_resolve_retirement_plan_with_witness_and_context(
        &self,
        session_id: i64,
        witness_sha256: &str,
        context: &CleanupResolveRetirementContext,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        let _git_deadline = context.deadline.map(crate::git::limit_git_until);
        self.cleanup_resolve_plan_with_limits_and_eligibility(
            session_id,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            true,
            false,
            true,
            Some(witness_sha256),
            Some(context),
        )
    }

    pub(super) fn cleanup_resolve_plan_with_limits(
        &self,
        session_id: i64,
        status_output_bytes: usize,
        status_path_fields: usize,
        inventory_output_bytes: usize,
        inventory_path_fields: usize,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        self.cleanup_resolve_plan_with_limits_and_eligibility(
            session_id,
            status_output_bytes,
            status_path_fields,
            inventory_output_bytes,
            inventory_path_fields,
            false,
            false,
            false,
            None,
            None,
        )
    }

    /// Rebuild the full recovery inventory under the lifecycle claim even when
    /// ordinary cleanup can now remove the session. The archive caller still
    /// verifies the original archive and target-history monotonicity.
    pub(crate) fn cleanup_resolve_revalidation_plan(
        &self,
        session_id: i64,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        self.cleanup_resolve_plan_with_limits_and_eligibility(
            session_id,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            true,
            false,
            false,
            None,
            None,
        )
    }
}

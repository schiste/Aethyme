//! Planning an acquisition.

use super::*;

impl HostResourceCoordinator {
    /// Read-only estimate. A later acquire may race and is authoritative.
    pub fn plan(
        &self,
        request: &HostResourceRequest,
    ) -> Result<HostResourcePlan, HostResourceError> {
        self.plan_with_queue(request).map(|(plan, _)| plan)
    }

    /// Plan including arrival order: earlier live waiters reserve what they
    /// demand. Read-only; dead waiter rows are ignored, not deleted.
    pub(super) fn plan_with_queue(
        &self,
        request: &HostResourceRequest,
    ) -> Result<(HostResourcePlan, HostResourceQueueReport), HostResourceError> {
        validate_request(request)?;
        let now = now_ms();
        let occupied = load_occupied(&self.conn)?;
        let (mut proposed, mut conflicts) =
            plan_allocations(request, &occupied, memory_admission_for(request))?;
        let live = wait_queue::live_waiters(&self.conn, now)?;
        let (own, ahead) = wait_queue::split_queue(&live, &request.request_id);
        append_queue_conflicts(request, &occupied, &ahead, &mut conflicts);
        proposed.retain(|allocation| {
            !conflicts.iter().any(|conflict| {
                conflict.resource_key == allocation.key
                    || (conflict.kind == "capacity"
                        && allocation.kind == "capacity"
                        && conflict
                            .requested
                            .split_once(':')
                            .is_some_and(|(pool, _)| pool == allocation.value))
            })
        });
        let demands = wait_queue::request_demands(request);
        let queue = wait_queue::queue_report(&demands, &occupied, &live, own, &ahead, now);
        Ok((
            HostResourcePlan {
                schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: request.request_id.clone(),
                available: conflicts.is_empty(),
                proposed,
                conflicts,
                advisory: true,
            },
            queue,
        ))
    }

    /// Live waiters in arrival order, without credentials. Read-only.
    pub fn waiting(&self) -> Result<Vec<HostResourceWaiter>, HostResourceError> {
        let now = now_ms();
        let live = wait_queue::live_waiters(&self.conn, now)?;
        Ok(wait_queue::waiter_inventory(&live, now))
    }

    /// Evidence from the most recent waiting acquisition on this coordinator.
    pub fn last_wait_stats(&self) -> Option<&HostResourceWaitStats> {
        self.last_wait.as_ref()
    }
}

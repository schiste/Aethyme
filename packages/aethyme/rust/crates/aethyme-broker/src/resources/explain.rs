//! Explaining an acquisition.

use super::*;

impl HostResourceCoordinator {
    /// Explain a plan using only read queries. The returned blocker records
    /// intentionally carry no ownership credential, and this method never
    /// reclaims, renews, or otherwise changes host state.
    pub fn explain(
        &self,
        request: &HostResourceRequest,
    ) -> Result<HostResourceExplanation, HostResourceError> {
        let (plan, queue) = self.plan_with_queue(request)?;
        let leases = self.list(false)?;
        let blockers = plan
            .conflicts
            .iter()
            .cloned()
            .map(|conflict| {
                let leases = leases_for_conflict(&conflict, &leases);
                let holders = leases.iter().map(host_resource_holder).collect();
                let os_bindable =
                    (conflict.kind == "tcp_port").then(|| any_port_bindable(&conflict.requested));
                let recovery = blocker_recovery(&conflict, &leases);
                HostResourceBlocker {
                    conflict,
                    leases,
                    holders,
                    os_bindable,
                    recovery,
                }
            })
            .collect::<Vec<_>>();
        let wait = wait_advice(&blockers);
        Ok(HostResourceExplanation {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: request.request_id.clone(),
            request_digest: request_digest(request)?,
            available: plan.available,
            proposed: plan.proposed,
            blockers,
            wait,
            queue: Some(queue),
        })
    }
}

//! Granting release requests whose holder stopped answering.

use super::*;

impl Broker {
    /// Grant every pending request whose holder is gone past the stale grace
    /// on all its leases covering the path (#360). A holder that is running,
    /// within its grace, or of unknown liveness is never granted against.
    pub fn grant_stale_lease_requests(&mut self) -> Result<Vec<i64>, BrokerOpError> {
        // The pending-only read: it skips the scan of the whole release
        // history that the full request list makes. A request is stale-grantable
        // only while its holder has an overlapping active lease, which is the
        // condition that read already requires, so the set is the same. `status`
        // runs this on every call, and the full list cost 7.5 s on the busiest
        // repository.
        let pending: Vec<_> = self
            .pending_lease_release_requests()?
            .into_iter()
            .filter(|request| request.state == crate::lease_requests::RequestState::Pending)
            .collect();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let liveness = self.lease_liveness(crate::clock::epoch_ms())?;
        let mut granted = Vec::new();
        for request in pending {
            let covering: Vec<_> = liveness
                .iter()
                .filter(|view| {
                    view.session_id == request.holder_session_id
                        && crate::leases::paths_overlap(&request.path, &view.path)
                })
                .collect();
            let gone_past_grace = !covering.is_empty()
                && covering.iter().all(|view| {
                    view.liveness == crate::lease_liveness::LeaseLiveness::Stale
                        && !view.liveness_evidence.holds
                });
            if gone_past_grace
                && self.release_for_request(
                    &request,
                    crate::lease_requests::GRANTED,
                    Some("holder_stale"),
                )?
            {
                granted.push(request.request_id);
            }
        }
        Ok(granted)
    }

    /// Sessions whose leases no longer hold: holder gone past the grace.
    pub(in super::super) fn sessions_released_by_grace(
        &self,
    ) -> Result<std::collections::HashSet<i64>, BrokerOpError> {
        Ok(crate::lease_liveness::released_by_grace(
            &self.lease_liveness(crate::clock::epoch_ms())?,
        ))
    }
}

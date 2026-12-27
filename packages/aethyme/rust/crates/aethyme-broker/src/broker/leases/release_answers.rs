//! Acknowledging and declining release requests.

use super::*;

impl Broker {
    /// The holder acknowledges a request: its leases on the path are released.
    pub fn ack_lease_release(
        &mut self,
        holder: i64,
        request_id: i64,
    ) -> Result<crate::lease_requests::LeaseReleaseRequest, BrokerOpError> {
        let request = self.pending_request_for_holder(request_id, holder)?;
        self.release_for_request(&request, crate::lease_requests::ACKED, None)?;
        self.lease_release_request(request_id)
    }

    /// The holder declines a request; its leases stay.
    pub fn decline_lease_release(
        &mut self,
        holder: i64,
        request_id: i64,
        reason: &str,
    ) -> Result<crate::lease_requests::LeaseReleaseRequest, BrokerOpError> {
        if reason.trim().is_empty() {
            return Err(BrokerOpError::LeaseRequestRefused {
                reason: "declining needs --reason".into(),
            });
        }
        let request = self.pending_request_for_holder(request_id, holder)?;
        self.store.append_event(
            crate::lease_requests::DECLINED,
            Some(holder),
            Some(&crate::lease_requests::outcome_payload(
                request_id,
                &request.path,
                Some(reason),
            )),
        )?;
        self.lease_release_request(request_id)
    }

    pub fn lease_release_request(
        &self,
        request_id: i64,
    ) -> Result<crate::lease_requests::LeaseReleaseRequest, BrokerOpError> {
        self.lease_release_requests()?
            .into_iter()
            .find(|request| request.request_id == request_id)
            .ok_or_else(|| BrokerOpError::LeaseRequestRefused {
                reason: format!("no lease release request {request_id}"),
            })
    }
}

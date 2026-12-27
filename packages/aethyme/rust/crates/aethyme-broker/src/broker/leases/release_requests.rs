//! Asking a holder to release a lease.

use super::*;

impl Broker {
    /// Pending release requests involving one session.
    pub(crate) fn session_pending_lease_release_requests(
        &self,
        session_id: i64,
    ) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
        let leases = self
            .store
            .active_leases_for_release_session(session_id, now_ms())?;
        let paths_by_holder = index_active_lease_paths_by_holder(
            leases
                .iter()
                .map(|lease| (lease.session_id, lease.path.as_str())),
        );
        crate::lease_requests::pending_requests_for_session(
            &self.store,
            session_id,
            |holder, path| holder_has_overlapping_active_lease(&paths_by_holder, holder, path),
        )
    }

    /// Ask every other session holding a lease on `path` to release it. One
    /// request per holder; an identical pending request is returned, not
    /// repeated. Requests against a holder already gone past its grace are
    /// granted at once.
    pub fn request_lease_release(
        &mut self,
        requester: i64,
        path: &str,
        reason: &str,
    ) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
        self.store.session(requester)?;
        let path = normalize_lease_path(path)?;
        if reason.trim().is_empty() {
            return Err(BrokerOpError::LeaseRequestRefused {
                reason: "a release request needs --reason".into(),
            });
        }
        let mut holders: Vec<i64> = self
            .store
            .active_leases()?
            .iter()
            .filter(|lease| {
                lease.session_id != requester && crate::leases::paths_overlap(&path, &lease.path)
            })
            .map(|lease| lease.session_id)
            .collect();
        holders.sort_unstable();
        holders.dedup();
        if holders.is_empty() {
            return Err(BrokerOpError::LeaseRequestRefused {
                reason: format!("no other session holds a lease on {path}"),
            });
        }
        let existing = self.lease_release_requests()?;
        let mut ids = Vec::new();
        for holder in holders {
            if let Some(pending) = existing.iter().find(|request| {
                request.state == crate::lease_requests::RequestState::Pending
                    && request.requester_session_id == requester
                    && request.holder_session_id == holder
                    && request.path == path
            }) {
                ids.push(pending.request_id);
                continue;
            }
            ids.push(self.store.append_release_request_with_note(
                requester,
                holder,
                &crate::lease_requests::request_payload(&path, requester, holder, reason),
            )?);
        }
        self.grant_stale_lease_requests()?;
        Ok(self
            .lease_release_requests()?
            .into_iter()
            .filter(|request| ids.contains(&request.request_id))
            .collect())
    }

    /// The pending request `request_id`, if `holder` is the one it asks.
    pub(in super::super) fn pending_request_for_holder(
        &self,
        request_id: i64,
        holder: i64,
    ) -> Result<crate::lease_requests::LeaseReleaseRequest, BrokerOpError> {
        let request = self
            .lease_release_requests()?
            .into_iter()
            .find(|request| request.request_id == request_id)
            .ok_or_else(|| BrokerOpError::LeaseRequestRefused {
                reason: format!("no lease release request {request_id}"),
            })?;
        if request.holder_session_id != holder {
            return Err(BrokerOpError::LeaseRequestRefused {
                reason: format!(
                    "request {request_id} asks session {}, not session {holder}",
                    request.holder_session_id
                ),
            });
        }
        if request.state != crate::lease_requests::RequestState::Pending {
            return Err(BrokerOpError::LeaseRequestRefused {
                reason: format!("request {request_id} is already {}", request.state.as_str()),
            });
        }
        Ok(request)
    }

    /// Release `holder`'s leases on a request's path and record `kind`.
    pub(in super::super) fn release_for_request(
        &mut self,
        request: &crate::lease_requests::LeaseReleaseRequest,
        kind: &str,
        reason: Option<&str>,
    ) -> Result<bool, BrokerOpError> {
        Ok(self.store.resolve_lease_release_request(
            request.request_id,
            request.holder_session_id,
            kind,
            reason,
        )?)
    }
}

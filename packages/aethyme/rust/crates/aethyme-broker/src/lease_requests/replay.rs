//! Replaying the event log into requests.

use super::*;

pub(super) fn requests_impl(
    store: &BrokerStore,
    holds: impl Fn(i64, &str) -> bool,
    view: RequestView,
) -> Result<Vec<LeaseReleaseRequest>, crate::BrokerOpError> {
    let pending_only = matches!(view, RequestView::Pending(_));
    let events = match view {
        RequestView::Pending(Some(id)) => store.session_lease_release_events(id)?,
        _ => store.lease_release_events()?,
    };
    let mut requests: Vec<LeaseReleaseRequest> = Vec::new();
    let mut request_ids = HashSet::<i64>::new();
    let mut outcome_resolutions = HashMap::<i64, RequestResolution>::new();
    for event in &events {
        let Some(payload) = event.payload_json.as_deref() else {
            continue;
        };
        if event.kind == REQUESTED {
            let Ok(requested) = serde_json::from_str::<RequestedPayload>(payload) else {
                continue;
            };
            request_ids.insert(event.id);
            requests.push(LeaseReleaseRequest {
                request_id: event.id,
                path: requested.path,
                requester_session_id: requested.requester_session_id,
                holder_session_id: requested.holder_session_id,
                reason: requested.reason,
                requested_at: event.ts,
                state: RequestState::Pending,
                resolved_at: None,
                resolution_reason: None,
            });
            continue;
        }
        let state = match event.kind.as_str() {
            ACKED => RequestState::Acked,
            DECLINED => RequestState::Declined,
            GRANTED => RequestState::Granted,
            _ => continue,
        };
        let Ok(outcome) = serde_json::from_str::<OutcomePayload>(payload) else {
            continue;
        };
        if request_ids.contains(&outcome.request_id) {
            record_resolution(
                &mut outcome_resolutions,
                outcome.request_id,
                RequestResolution {
                    event_id: event.id,
                    resolved_at: event.ts,
                    state,
                    reason: outcome.reason,
                },
            );
        }
    }

    if pending_only {
        // Explicit outcomes always resolve a request. A request without a
        // currently held overlapping lease is also resolved, even when its
        // original release event has been pruned. Filtering before scanning
        // historical releases keeps compact status proportional to candidates.
        requests.retain(|request| {
            !outcome_resolutions.contains_key(&request.request_id)
                && holds(request.holder_session_id, &request.path)
        });
    }

    let mut resolutions = outcome_resolutions.clone();
    let mut held_by_request = HashMap::<i64, bool>::new();
    let mut release_resolutions = HashMap::<i64, RequestResolution>::new();
    let mut release_scan_after = HashMap::<i64, i64>::new();
    let mut release_scan_before = HashMap::<i64, Option<(i64, i64)>>::new();
    let mut requests_by_holder = HashMap::<i64, Vec<usize>>::new();
    let mut requests_by_requester = HashMap::<i64, Vec<usize>>::new();
    for (index, request) in requests.iter().enumerate() {
        requests_by_holder
            .entry(request.holder_session_id)
            .or_default()
            .push(index);
        requests_by_requester
            .entry(request.requester_session_id)
            .or_default()
            .push(index);
        held_by_request.insert(
            request.request_id,
            holds(request.holder_session_id, &request.path),
        );
        let outcome_boundary = outcome_resolutions
            .get(&request.request_id)
            .map(|outcome| (outcome.event_id, outcome.resolved_at));
        release_scan_after
            .entry(request.holder_session_id)
            .and_modify(|first_id| *first_id = (*first_id).min(request.request_id))
            .or_insert(request.request_id);
        match release_scan_before.entry(request.holder_session_id) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(outcome_boundary);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let before = match (*entry.get(), outcome_boundary) {
                    (Some(current), Some(next)) => {
                        Some((current.0.max(next.0), current.1.max(next.1)))
                    }
                    (None, _) | (_, None) => None,
                };
                entry.insert(before);
            }
        }
    }

    let first_request_id = requests.iter().map(|request| request.request_id).min();
    if let Some(first) = first_request_id {
        let requester_ids: Vec<_> = requests_by_requester.keys().copied().collect();
        for (requester, event_id, resolved_at) in
            store.lease_request_closure_events_since(first, &requester_ids)?
        {
            let Some(requester_requests) = requests_by_requester.get(&requester) else {
                continue;
            };
            for request in requester_requests.iter().map(|index| &requests[*index]) {
                if request.request_id < event_id {
                    record_resolution(
                        &mut resolutions,
                        request.request_id,
                        RequestResolution {
                            event_id,
                            resolved_at,
                            state: RequestState::Cancelled,
                            reason: Some("requester_closed".into()),
                        },
                    );
                }
            }
        }
    }

    let release_events = match (view, first_request_id) {
        (RequestView::Pending(_), _) | (_, None) => Vec::new(),
        (RequestView::All, Some(first)) => store.lease_release_events_since(first)?,
        (RequestView::Status(now_ms), Some(first)) => {
            let _span = crate::phase_telemetry::span("status_lease_release_candidates");
            let since = now_ms.saturating_sub(STATUS_WINDOW_MS);
            // Releases cannot resolve a still-held request. Otherwise a release
            // can be visible itself, or mask a recent outcome or closure. Load
            // each candidate holder's entire window to preserve event ordering
            // even when an expiry was backdated.
            let mut unheld = HashSet::new();
            let mut recent = HashSet::new();
            for request in &requests {
                if held_by_request[&request.request_id] {
                    continue;
                }
                unheld.insert(request.holder_session_id);
                if resolutions
                    .get(&request.request_id)
                    .is_some_and(|r| r.resolved_at >= since)
                {
                    recent.insert(request.holder_session_id);
                }
            }
            store.status_lease_release_events(first, since, &recent, &unheld)?
        }
    };
    for event in &release_events {
        let Some(holder_session_id) = event.session_id else {
            continue;
        };
        let Some(holder_requests) = requests_by_holder.get(&holder_session_id) else {
            continue;
        };
        if release_scan_after
            .get(&holder_session_id)
            .is_none_or(|first| event.id <= *first)
        {
            continue;
        }
        if let Some(Some((before_id, before_ts))) = release_scan_before.get(&holder_session_id)
            && event.id >= *before_id
            && event.ts > *before_ts
        {
            continue;
        }
        let Some(payload) = event.payload_json.as_deref() else {
            continue;
        };
        let Ok(released) = serde_json::from_str::<ReleasedPayload>(payload) else {
            continue;
        };
        {
            for request in holder_requests.iter().map(|index| &requests[*index]) {
                if request.request_id >= event.id
                    || !crate::leases::paths_overlap(&request.path, &released.path)
                {
                    continue;
                }
                let explicit_outcome = outcome_resolutions.get(&request.request_id);
                // Paired acknowledgement and grant releases are recorded
                // before their outcome event in the same operation.
                let paired_outcome = explicit_outcome.is_some_and(|outcome| {
                    outcome.event_id > event.id
                        && ((outcome.state == RequestState::Acked
                            && released.reason.as_deref() == Some("request_acked"))
                            || (outcome.state == RequestState::Granted
                                && released.reason.as_deref() == Some("request_granted")))
                });
                if paired_outcome {
                    continue;
                }
                // A request can cover several leases. Keep the final
                // overlapping release as its resolution only when the
                // holder no longer has any active lease for the requested
                // path; an earlier partial release must leave it pending.
                if held_by_request.get(&request.request_id) != Some(&false) {
                    continue;
                }
                let candidate = RequestResolution {
                    event_id: event.id,
                    resolved_at: event.ts,
                    state: RequestState::Released,
                    reason: Some(
                        released
                            .reason
                            .clone()
                            .unwrap_or_else(|| "lease_released".to_string()),
                    ),
                };
                match release_resolutions.entry(request.request_id) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(candidate);
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry)
                        if candidate.event_id > entry.get().event_id =>
                    {
                        entry.insert(candidate);
                    }
                    std::collections::hash_map::Entry::Occupied(_) => {}
                }
            }
        }
    }

    for (request_id, resolution) in release_resolutions {
        record_resolution(&mut resolutions, request_id, resolution);
    }

    for request in &mut requests {
        if let Some(resolution) = resolutions.remove(&request.request_id) {
            request.state = resolution.state;
            request.resolved_at = Some(resolution.resolved_at);
            request.resolution_reason = resolution.reason;
        }
    }

    let mut requester_closed_at = HashMap::<i64, Option<i64>>::new();
    for request in &mut requests {
        if request.state != RequestState::Pending {
            continue;
        }
        if held_by_request.get(&request.request_id) == Some(&false) {
            request.state = RequestState::Released;
            request.resolution_reason = Some("release_evidence_unavailable".into());
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) =
            requester_closed_at.entry(request.requester_session_id)
        {
            let closed_at = match store.session(request.requester_session_id) {
                Ok(session) if session.status.is_closed() => {
                    Some(session.closed_at.unwrap_or(session.updated_at))
                }
                Ok(_) | Err(crate::BrokerError::SessionNotFound(_)) => None,
                Err(error) => return Err(error.into()),
            };
            entry.insert(closed_at);
        }
        if let Some(Some(closed_at)) = requester_closed_at.get(&request.requester_session_id)
            && *closed_at >= request.requested_at
        {
            request.state = RequestState::Cancelled;
            request.resolved_at = Some(*closed_at);
            request.resolution_reason = Some("requester_closed".into());
        }
    }
    match view {
        RequestView::Pending(_) => requests.retain(|r| r.state == RequestState::Pending),
        RequestView::Status(now_ms) => requests.retain(|r| {
            r.state == RequestState::Pending
                || r.resolved_at
                    .is_some_and(|at| now_ms.saturating_sub(at) < STATUS_WINDOW_MS)
        }),
        RequestView::All => {}
    }
    Ok(requests)
}

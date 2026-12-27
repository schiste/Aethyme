//! Recorded peer ownership and the pre-edit decision.

use super::*;

/// Stable, bounded observations of recorded peer ownership relevant to this session.
pub(crate) fn session_peer_view(
    broker: &Broker,
    session_id: i64,
) -> Result<serde_json::Value, crate::BrokerError> {
    recorded_peer_view(broker.store_ref(), session_id)
}

fn recorded_peer_view(
    store: &BrokerStore,
    session_id: i64,
) -> Result<serde_json::Value, crate::BrokerError> {
    recorded_peer_view_with_rows_digest(store, session_id).map(|(view, _)| view)
}

/// The recorded peer view plus a digest of every overlap and scope row (the
/// view itself lists only the first ten), so the hook can tell a changed
/// overlap set from a repeat without widening the status document.
pub(super) fn recorded_peer_view_with_rows_digest(
    store: &BrokerStore,
    session_id: i64,
) -> Result<(serde_json::Value, String), crate::BrokerError> {
    use sha2::{Digest, Sha256};
    let leases = store.session_peer_lease_overlaps(session_id, now_ms())?;
    let scopes = {
        let _span = crate::phase_telemetry::span("peer_view_scopes");
        store.session_peer_scopes(session_id)?
    };
    // Both store queries return rows ordered by peer session ID. Read only
    // the earliest relevant assignment and keep the same priority on both
    // sides of an overlap, so two sessions cannot both decide to wait.
    let earliest = leases
        .first()
        .map(|entry| entry.0)
        .into_iter()
        .chain(scopes.first().map(|entry| entry.0))
        .min();
    let decision = {
        let _span = crate::phase_telemetry::span("peer_view_pre_edit");
        pre_edit_decision(store, session_id, earliest)?
    };
    let all = serde_json::json!({"leases": leases, "scopes": scopes, "pre_edit": decision});
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&all).expect("serializable peer records"))
    );
    let rows_digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&serde_json::json!([all["leases"], all["scopes"]]))
                .expect("serializable peer records")
        )
    );
    let lease_rows = all["leases"].as_array().expect("lease records");
    let scope_rows = all["scopes"].as_array().expect("scope records");
    Ok((
        serde_json::json!({
            "lease_count": lease_rows.len(), "scope_count": scope_rows.len(),
            "leases": lease_rows.iter().take(10).collect::<Vec<_>>(),
            "scopes": scope_rows.iter().take(10).collect::<Vec<_>>(),
            "pre_edit": all["pre_edit"],
            "digest": hash, "source": "recorded",
        }),
        rows_digest,
    ))
}

/// The pre-edit instruction for an ordinary overlap with an earlier live
/// session; the hook renders its `wait` action as "coordinate".
pub(super) const OVERLAP_WAIT_INSTRUCTION: &str = "An earlier session is also editing overlapping paths (informational: path leases never block your edits or submit). Prefer disjoint paths, and coordinate with that session only if you change the same lines.";

fn pre_edit_decision(
    store: &BrokerStore,
    session_id: i64,
    earliest_peer: Option<i64>,
) -> Result<serde_json::Value, crate::BrokerError> {
    let own = store.session(session_id)?;
    if own.status.is_closed() {
        return Ok(serde_json::json!({
            "action": "wait",
            "instruction": "Start a live session before editing.",
        }));
    }
    let Some(peer_id) = earliest_peer else {
        return Ok(serde_json::json!({
            "action": "continue",
            "instruction": "No recorded overlap on your leased paths or declared scopes. Follow the session's next action.",
        }));
    };

    let peer = store.session(peer_id)?;
    let same_task = own
        .task
        .as_deref()
        .zip(peer.task.as_deref())
        .is_some_and(|(mine, theirs)| {
            crate::duplicate_work::matching_task_descriptions(mine, theirs)
        });
    let (action, instruction) = if peer.status.is_closed() {
        (
            "wait",
            "Peer ownership changed during this observation. Read the scoped session view again before editing the overlapping paths.",
        )
    } else if peer.id > session_id {
        (
            "continue",
            "Your session was registered first. Follow its next action and coordinate with the peer before integrating overlapping changes.",
        )
    } else if same_task
        && matches!(
            peer.status,
            crate::SessionStatus::Active | crate::SessionStatus::Idle
        )
    {
        (
            "yield",
            "Confirm the assignments match before editing. Preserve any existing work. If your checkout is unchanged, use the guarded duplicate close command.",
        )
    } else {
        ("wait", OVERLAP_WAIT_INSTRUCTION)
    };
    // Bound and normalize user-supplied task labels in the default brief.
    let task = peer.task.as_deref().map(|label| {
        let mut chars = label.chars();
        let bounded: String = chars.by_ref().take(160).collect();
        let mut preview = bounded.split_whitespace().collect::<Vec<_>>().join(" ");
        if chars.next().is_some() {
            preview.push('…');
        }
        preview
    });
    let command = (action == "yield").then(|| {
        format!("aethyme broker finish close --session {session_id} --duplicate-of {peer_id}")
    });
    Ok(serde_json::json!({
        "action": action, "instruction": instruction, "command": command,
        "peer": {"session_id": peer_id, "task": task, "recorded_status": peer.status},
    }))
}

//! One lease as an export item.

use super::*;

pub(super) fn project_lease(
    lease: &Lease,
    owner_status: SessionStatus,
    active_leases: &[Lease],
    routing: &BTreeMap<String, Vec<String>>,
    source_time: i64,
) -> LeaseRoutingItem {
    let state = lease_state(lease, owner_status, source_time);
    let mut conflicts = if state == LeaseExportState::Active {
        active_leases
            .iter()
            .filter(|other| other.session_id != lease.session_id)
            .filter(|other| crate::leases::paths_overlap(&lease.path, &other.path))
            .map(|other| other.session_id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    conflicts.sort_unstable();
    conflicts.dedup();
    let routing_categories = routing
        .iter()
        .filter(|(_, paths)| {
            paths
                .iter()
                .any(|path| crate::leases::paths_overlap(&lease.path, path))
        })
        .map(|(category, _)| category.clone())
        .collect();
    LeaseRoutingItem {
        lease_id: lease.id,
        owner_session_id: lease.session_id,
        path: lease.path.clone(),
        path_kind: if lease.path.ends_with('/') {
            LeaseExportPathKind::Directory
        } else {
            LeaseExportPathKind::Exact
        },
        lease_kind: lease.kind,
        created_at: lease.created_at,
        expires_at: lease.expires_at,
        state,
        conflict_state: if conflicts.is_empty() {
            LeaseExportConflictState::None
        } else {
            LeaseExportConflictState::Overlapping
        },
        conflicting_session_ids: conflicts,
        routing_categories,
    }
}

fn lease_state(lease: &Lease, owner_status: SessionStatus, source_time: i64) -> LeaseExportState {
    if lease.released_at.is_some() {
        LeaseExportState::Released
    } else if lease.expires_at.is_some_and(|expiry| expiry <= source_time) {
        LeaseExportState::Expired
    } else if matches!(
        owner_status,
        SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
    ) {
        LeaseExportState::Active
    } else {
        LeaseExportState::InactiveOwner
    }
}

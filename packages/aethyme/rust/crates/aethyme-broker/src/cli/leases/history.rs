//! Owners of shared edits and the coordination history.

#[derive(Debug, serde::Serialize)]
pub(super) struct SharedEditOwnerGroup {
    pub(super) session_id: i64,
    pub(super) owner_status: crate::SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) owner_context: Option<String>,
    pub(super) owner_worktree: String,
    pub(super) claims: Vec<SharedEditOwnerClaim>,
    pub(super) safe_next_actions: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct SharedEditOwnerClaim {
    pub(super) requested_path: String,
    pub(super) lease_path: String,
    pub(super) relation: crate::LeaseOverlapRelation,
    pub(super) kind: crate::LeaseKind,
    pub(super) expires_at: Option<i64>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct CoordinationHistoryDrilldown {
    pub(super) loaded: bool,
    pub(super) release_requests_command: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) notes_command: Option<String>,
}

pub(super) fn shared_edit_owner_groups(report: &crate::LeasePlan) -> Vec<SharedEditOwnerGroup> {
    let mut groups = std::collections::BTreeMap::new();
    for path in &report.paths {
        for overlap in &path.conflicts {
            let owner = groups
                .entry(overlap.session_id)
                .or_insert_with(|| SharedEditOwnerGroup {
                    session_id: overlap.session_id,
                    owner_status: overlap.owner_status,
                    owner_context: overlap.owner_context.clone(),
                    owner_worktree: overlap.owner_worktree.clone(),
                    claims: Vec::new(),
                    safe_next_actions: Vec::new(),
                });
            owner.claims.push(SharedEditOwnerClaim {
                requested_path: path.path.clone(),
                lease_path: overlap.path.clone(),
                relation: overlap.relation,
                kind: overlap.kind,
                expires_at: overlap.expires_at,
            });
            for action in &overlap.safe_next_actions {
                if !owner.safe_next_actions.contains(action) {
                    owner.safe_next_actions.push(action.clone());
                }
            }
        }
    }
    groups.into_values().collect()
}

pub(super) fn coordination_history_drilldown(
    session_id: Option<i64>,
) -> CoordinationHistoryDrilldown {
    CoordinationHistoryDrilldown {
        loaded: false,
        release_requests_command: "aethyme broker status --full --json",
        notes_command: session_id
            .map(|id| format!("aethyme broker advanced note list --session {id}")),
    }
}

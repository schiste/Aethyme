//! Choosing the session an event belongs to.

use super::*;

pub(super) fn select_owner(
    candidates: &[ExternalEventOwnershipCandidate],
    pr_session: Option<i64>,
) -> OwnerSelection {
    if let Some(pr_session) = pr_session {
        let matches = candidates
            .iter()
            .filter(|candidate| candidate.session_id == pr_session)
            .collect::<Vec<_>>();
        if matches.len() == 1 {
            return owner_from_candidate(matches[0]);
        }
    }
    match candidates {
        [] => OwnerSelection::None,
        [candidate] => owner_from_candidate(candidate),
        _ => OwnerSelection::Ambiguous,
    }
}

fn owner_from_candidate(candidate: &ExternalEventOwnershipCandidate) -> OwnerSelection {
    OwnerSelection::One {
        session_id: candidate.session_id,
        queue_entry_id: if candidate.queue_entry_ids.len() == 1 {
            Some(candidate.queue_entry_ids[0])
        } else {
            None
        },
    }
}

pub(super) fn local_repository_identity(broker: &Broker) -> Result<String, ExternalEventError> {
    let remotes =
        broker
            .repo_handle()
            .remotes()
            .map_err(|error| ExternalEventError::RepositoryIdentity {
                reason: error.to_string(),
            })?;
    let remote = if remotes.iter().any(|remote| remote == "origin") {
        "origin"
    } else if remotes.len() == 1 {
        &remotes[0]
    } else {
        return Err(ExternalEventError::RepositoryIdentity {
            reason: if remotes.is_empty() {
                "no Git remote is configured".into()
            } else {
                "multiple remotes are configured and none is named origin".into()
            },
        });
    };
    Ok(broker
        .repo_handle()
        .resolve_remote_target(remote, None)?
        .coordination_key)
}

pub(crate) fn aggregate_ownership_candidates(
    rows: Vec<(i64, Option<i64>, String)>,
) -> Vec<ExternalEventOwnershipCandidate> {
    let mut grouped: BTreeMap<i64, (BTreeSet<i64>, BTreeSet<String>)> = BTreeMap::new();
    for (session_id, queue_entry_id, evidence) in rows {
        let entry = grouped.entry(session_id).or_default();
        if let Some(queue_entry_id) = queue_entry_id {
            entry.0.insert(queue_entry_id);
        }
        entry.1.insert(evidence);
    }
    grouped
        .into_iter()
        .map(
            |(session_id, (queue_entry_ids, evidence))| ExternalEventOwnershipCandidate {
                session_id,
                queue_entry_ids: queue_entry_ids.into_iter().collect(),
                evidence: evidence.into_iter().collect(),
            },
        )
        .collect()
}

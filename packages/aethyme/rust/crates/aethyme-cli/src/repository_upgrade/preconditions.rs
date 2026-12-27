//! Sessions, dirty paths and leases a plan depends on.

use super::*;

pub(super) fn active_session_preconditions(
    repo: &Path,
    excluded_session_id: Option<i64>,
) -> Result<Vec<UpgradeActiveSessionPrecondition>, String> {
    let checkout = aethyme_broker::GitRepo::discover(repo).map_err(|error| error.to_string())?;
    let main_root = checkout.main_root().map_err(|error| error.to_string())?;
    if !main_root.join(aethyme_broker::BROKER_DB_RELPATH).is_file() {
        return Ok(Vec::new());
    }
    let mut broker =
        aethyme_broker::Broker::open_snapshot(repo).map_err(|error| error.to_string())?;
    let mut sessions = broker
        .store()
        .live_sessions()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|session| Some(session.id) != excluded_session_id)
        .filter(|session| {
            matches!(
                session.status,
                aethyme_broker::SessionStatus::Active
                    | aethyme_broker::SessionStatus::Idle
                    | aethyme_broker::SessionStatus::Stale
            )
        })
        .map(|session| {
            let contract = session.repository_contract;
            UpgradeActiveSessionPrecondition {
                session_id: session.id,
                status: session.status,
                repository_schema: contract
                    .as_ref()
                    .and_then(|contract| contract.repository_schema),
                deployment_state_digest: contract
                    .as_ref()
                    .map(|contract| contract.deployment_state_digest.clone()),
                aethyme_version: contract
                    .as_ref()
                    .map(|contract| contract.aethyme_version.clone()),
                gate_definition_digest: contract
                    .and_then(|contract| contract.gate_definition_digest),
            }
        })
        .collect::<Vec<_>>();
    sessions.sort_by_key(|session| session.session_id);
    Ok(sessions)
}

pub(super) fn dirty_paths(repo: &Path) -> Result<Vec<String>, String> {
    let output = git_bytes(
        repo,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let records = output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .collect::<Vec<_>>();
    let mut paths = BTreeSet::new();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        if record.len() < 4 || record[2] != b' ' {
            return Err("cannot parse repository dirty-path status".into());
        }
        let status = &record[..2];
        let path = std::str::from_utf8(&record[3..])
            .map_err(|_| "repository upgrade paths must be valid UTF-8".to_string())?;
        paths.insert(path.to_string());
        if status.iter().any(|byte| matches!(byte, b'R' | b'C')) {
            index += 1;
            let source = records
                .get(index)
                .ok_or_else(|| "cannot parse renamed repository dirty path".to_string())?;
            let source = std::str::from_utf8(source)
                .map_err(|_| "repository upgrade paths must be valid UTF-8".to_string())?;
            paths.insert(source.to_string());
        }
        index += 1;
    }
    Ok(paths.into_iter().collect())
}

pub(super) fn paths_overlap(left: &str, right: &str) -> bool {
    left == right
        || (left.ends_with('/') && right.starts_with(left))
        || (right.ends_with('/') && left.starts_with(right))
}

pub(super) fn relevant_leases(
    repo: &Path,
    planned_paths: &[String],
    excluded_session_id: Option<i64>,
) -> Result<Vec<UpgradeRelevantLease>, String> {
    let checkout = aethyme_broker::GitRepo::discover(repo).map_err(|error| error.to_string())?;
    let main_root = checkout.main_root().map_err(|error| error.to_string())?;
    if !main_root.join(aethyme_broker::BROKER_DB_RELPATH).is_file() {
        return Ok(Vec::new());
    }
    let mut broker =
        aethyme_broker::Broker::open_snapshot(repo).map_err(|error| error.to_string())?;
    let mut leases = broker
        .store()
        .active_leases()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|lease| Some(lease.session_id) != excluded_session_id)
        .filter_map(|lease| {
            let overlapping_planned_paths = planned_paths
                .iter()
                .filter(|path| paths_overlap(&lease.path, path))
                .cloned()
                .collect::<Vec<_>>();
            (!overlapping_planned_paths.is_empty()).then_some(UpgradeRelevantLease {
                lease_id: lease.id,
                session_id: lease.session_id,
                path: lease.path,
                kind: lease.kind,
                expires_at: lease.expires_at,
                overlapping_planned_paths,
            })
        })
        .collect::<Vec<_>>();
    leases.sort_by(|left, right| {
        left.session_id
            .cmp(&right.session_id)
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.lease_id.cmp(&right.lease_id))
    });
    Ok(leases)
}

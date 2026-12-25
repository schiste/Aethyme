//! Selecting a repository, its planner and the clock.

use super::*;

pub(crate) fn selected_repository_identity(path: &Path) -> io::Result<wire::RepositoryIdentity> {
    let (repository, broker) = Repository::open(path)?;
    drop(broker);
    Ok(wire::RepositoryIdentity {
        key: repository.key()?,
        repository_uuid: repository.uuid,
        root: repository.root,
        common_dir: repository.common_dir,
    })
}

pub(super) fn plan(
    expected: &Repository,
    operation: &JobOperation,
    deadline: Instant,
) -> Result<serde_json::Value, String> {
    let (current, mut broker) = Repository::open(&expected.root).map_err(|e| e.to_string())?;
    if &current != expected {
        return Err("repository identity changed before execution".into());
    }
    let JobOperation::GcPlan {
        include_active_gate_cache,
        full_scan,
    } = operation;
    let plan = broker
        .gc_plan_for_service(*include_active_gate_cache, *full_scan, deadline)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(plan).map_err(|e| e.to_string())
}

pub(super) fn now_ms() -> io::Result<i64> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(other)?
            .as_millis(),
    )
    .map_err(other)
}

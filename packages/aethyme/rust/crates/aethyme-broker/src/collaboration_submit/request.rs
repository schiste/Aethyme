//! The inputs and request of a submit capture.

use super::*;

/// Read the session's worktree and head.
pub(super) fn inputs(
    broker: &mut crate::Broker,
    session: i64,
    project: ProjectKey,
) -> Result<Prepared, String> {
    let info = broker
        .store()
        .session(session)
        .map_err(|error| error.to_string())?;
    let worktree = PathBuf::from(&info.worktree_path);
    let checkout = crate::GitRepo::discover(&worktree).map_err(|error| error.to_string())?;
    let head = checkout.head_commit().map_err(|error| error.to_string())?;
    Ok(Prepared {
        project,
        session,
        worktree,
        head,
    })
}

/// The exact capture request for `result`, whose base is its merge base
/// with `base_ref`, the commit the submit verifies against.
pub(super) fn request(
    prepared: &Prepared,
    base_ref: &str,
    result: &str,
    policy: CapturePolicy,
) -> Result<CaptureRequest, String> {
    let checkout =
        crate::GitRepo::discover(&prepared.worktree).map_err(|error| error.to_string())?;
    let base = checkout
        .merge_base(base_ref, result)
        .map_err(|error| error.to_string())?;
    let session = prepared.session;
    let digest: String = Sha256::digest(
        format!(
            "aethyme submit capture v0\0{session}\0{base}\0{result}\0{}",
            policy.as_str()
        )
        .as_bytes(),
    )
    .iter()
    .take(20)
    .map(|byte| format!("{byte:02x}"))
    .collect();
    Ok(CaptureRequest {
        operation_id: OperationId::parse(&format!("submit:{digest}"))
            .map_err(|error| error.to_string())?,
        repository: prepared.worktree.clone(),
        base: CommitOid::parse(&base).map_err(|error| error.to_string())?,
        result: CommitOid::parse(result).map_err(|error| error.to_string())?,
        policy,
        retention: RetentionBoundary::UntilReleased,
    })
}

//! Turning an artifact claim into a resource request.

use super::*;

pub(super) fn invalid(message: &str) -> Error {
    Error::Invalid(message.into())
}

pub(super) fn resource_request(
    repository: &str,
    session_id: i64,
    worktree_path: &str,
    path: &str,
    nonce: &str,
) -> HostResourceRequest {
    HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("artifact:{nonce}"),
        repository: repository.into(),
        worktree_fingerprint: ObjectDigest::of(worktree_path.as_bytes()).hex(),
        run_id: format!("artifact-session:{session_id}:{nonce}"),
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![HostResourceRequirement {
            key: "generated_artifact".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: format!(
                    "generated-artifact:{repository}:{}",
                    ObjectDigest::of(path.as_bytes()).hex()
                ),
            },
        }],
    }
}

pub(crate) fn request(
    broker: &Broker,
    cwd: &Path,
    session_id: i64,
    path: &str,
) -> Result<HostResourceRequest, Error> {
    let folded = normalized_path(path)?;
    let session = broker.store_ref().session(session_id)?;
    if session.status.is_closed() {
        return Err(invalid("the session is closed"));
    }
    let checkout = crate::GitRepo::discover(cwd)?;
    let root = checkout.root().canonicalize()?;
    if root != PathBuf::from(&session.worktree_path).canonicalize()? || cwd.canonicalize()? != root
    {
        return Err(invalid("run from the named session's own worktree root"));
    }
    reject_aliases(&root, path)?;
    let repository = broker.worktree_root_plan()?.repository_key;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("clock precedes the request identity epoch"))?
        .as_nanos();
    // This is a public one-shot request ID, not an ownership credential. Any
    // collision is refused by the supervised runner's existing replay fence.
    let nonce = format!(
        "{}:{epoch}:{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    Ok(resource_request(
        &repository,
        session.id,
        &session.worktree_path,
        &folded,
        &nonce,
    ))
}

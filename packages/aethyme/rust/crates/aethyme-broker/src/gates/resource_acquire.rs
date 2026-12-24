//! Releasing and acquiring gate resources.

use super::*;

/// Give back a grant a gate holds while it has no slot (a handoff that failed,
/// was refused, or re-queues). A failed release is reported, and the lease
/// then lapses through its TTL and holder PID.
pub(super) fn release_gate_resources(resource_runtime: &mut Option<GateResourceRuntime>) {
    if let Some(mut resources) = resource_runtime.take() {
        crate::warn_unrecorded(
            "release a gate's host resources it held for a verification slot",
            resources.release(),
        );
    }
}

/// Why a gate's host resources were not granted.
pub(super) enum GateResourceRefusal {
    /// Ordinary contention: another holder or an earlier waiter has them.
    Contended(String),
    /// Anything waiting cannot resolve.
    Failed(String),
}

impl GateResourceRefusal {
    fn into_message(self) -> String {
        match self {
            Self::Contended(message) | Self::Failed(message) => message,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn acquire_gate_resources(
    gate: &Gate,
    repository: &str,
    checkout_root: &Path,
    tree: &str,
    worker_id: &str,
    progress: &dyn GateProgressSink,
    deadline: Option<Instant>,
    storage: GateStorageLocations,
) -> Result<Option<GateResourceRuntime>, String> {
    acquire_gate_resources_within(
        gate,
        repository,
        checkout_root,
        tree,
        worker_id,
        progress,
        deadline,
        storage,
        None,
    )
    .map_err(GateResourceRefusal::into_message)
}

/// [`acquire_gate_resources`], waiting at most `wait_limit` when one is given
/// (zero makes a single attempt that records no waiter), and telling ordinary
/// contention from other refusals.
///
/// `repository` is the coordination key the caller resolved while its
/// checkout existed: a gate waiting after it gave its verification slot back
/// no longer has that checkout, and resolving the key from a removed checkout
/// degrades to a different key, which would wait on (and lease) another cache.
#[allow(clippy::too_many_arguments)]
pub(super) fn acquire_gate_resources_within(
    gate: &Gate,
    repository: &str,
    checkout_root: &Path,
    tree: &str,
    worker_id: &str,
    progress: &dyn GateProgressSink,
    deadline: Option<Instant>,
    storage: GateStorageLocations,
    wait_limit: Option<Duration>,
) -> Result<Option<GateResourceRuntime>, GateResourceRefusal> {
    if gate.resources.is_empty() && gate.managed_cache.is_none() {
        return Ok(None);
    }
    let worktree_fingerprint = sha256_text(&checkout_root.to_string_lossy());
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let request_id = sha256_text(&format!(
        "{repository}:{worktree_fingerprint}:{tree}:{}:{worker_id}:{nonce}",
        std::process::id()
    ));
    let mut resources = gate.resources.clone();
    if let Some(cache) = &gate.managed_cache {
        resources.push(crate::HostResourceRequirement {
            key: "managed_cache".into(),
            resource: crate::HostResourceKind::ExclusiveKey {
                name: managed_cache_lease_name(repository, &cache.key),
            },
        });
    }
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id,
        repository: repository.to_owned(),
        worktree_fingerprint,
        run_id: format!("{}-{}", worker_id, short_tree_hash(tree)),
        ttl_seconds: gate.resource_ttl_seconds,
        holder_pid: Some(std::process::id()),
        resources,
    };
    let resource_db_path = storage
        .resource_db_path()
        .map_err(GateResourceRefusal::Failed)?;
    let mut coordinator = crate::HostResourceCoordinator::open(&resource_db_path)
        .map_err(|error| GateResourceRefusal::Failed(error.to_string()))?;
    let mut next_report = std::time::Instant::now();
    let configured_wait = Duration::from_secs(gate.resource_wait_seconds);
    let wait = if progress.early_verification_cancelled().is_some() {
        Duration::ZERO
    } else {
        deadline.map_or(configured_wait, |d| {
            d.saturating_duration_since(Instant::now())
                .min(configured_wait)
        })
    };
    let wait = wait_limit.map_or(wait, |limit| wait.min(limit));
    let grant = coordinator
        .acquire_with_wait(&request, wait, |message| {
            let now = std::time::Instant::now();
            if now >= next_report {
                progress.report(&format!(
                    "gate {} waiting for host resources: {}",
                    gate.name, message
                ));
                next_report = now + Duration::from_secs(5);
            }
        })
        .map_err(|error| match &error {
            crate::HostResourceError::Conflict { code, .. } if code == "resource_contention" => {
                GateResourceRefusal::Contended(error.to_string())
            }
            _ => GateResourceRefusal::Failed(error.to_string()),
        })?;
    Ok(Some(GateResourceRuntime {
        grant,
        ttl_seconds: gate.resource_ttl_seconds,
        resource_db_path,
    }))
}

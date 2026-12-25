//! Validating the targets of a batch and digesting them.

use super::*;

pub(super) fn refused(session_id: i64, reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::CleanupResolveRefused {
        id: session_id,
        reason: reason.into(),
    }
}

pub(crate) fn validated_targets(ids: &[i64]) -> Result<Vec<i64>, BrokerOpError> {
    if ids.is_empty() || ids.len() > MAX_CLEANUP_RESOLVE_BATCH_TARGETS {
        return Err(refused(
            0,
            format!(
                "recovery requires between 1 and {MAX_CLEANUP_RESOLVE_BATCH_TARGETS} exact session IDs"
            ),
        ));
    }
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    if let Some(id) = ids.iter().find(|id| **id <= 0) {
        return Err(refused(*id, "session IDs must be positive"));
    }
    if let Some(pair) = ids.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(refused(pair[0], "duplicate session ID in recovery batch"));
    }
    Ok(ids)
}

pub(super) fn batch_digest(
    repository: &str,
    allow_adopted: bool,
    targets: &[CleanupResolveBatchTarget],
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"aethyme.cleanup.resolve-batch/v1\0");
    hash.update((repository.len() as u64).to_be_bytes());
    hash.update(repository.as_bytes());
    hash.update([u8::from(allow_adopted)]);
    hash.update((targets.len() as u64).to_be_bytes());
    for target in targets {
        hash.update(target.session_id.to_be_bytes());
        for field in [
            target.worktree_path.as_deref().unwrap_or_default(),
            target
                .target_origin
                .map(SessionOrigin::as_str)
                .unwrap_or_default(),
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        hash.update([u8::from(target.already_removed)]);
        // Per-item confirmations already bind content, path and cleanup policy.
        // Blocker prose is diagnostic and must not become unstable authority.
        match target.confirmation.as_deref() {
            Some(confirmation) => {
                hash.update([1]);
                hash.update((confirmation.len() as u64).to_be_bytes());
                hash.update(confirmation.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    format!("{:x}", hash.finalize())
}

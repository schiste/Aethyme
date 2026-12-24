//! Recovering rotation debt for a cache sweep.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn recover_rotation_debt_for_cache_sweep_with_binding(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    resource_db_path: &Path,
    repository: &str,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    deadline: Instant,
) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError> {
    if !preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Err(rotation_debt::RecoveryError {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "preparation-cache root differs from the broker's captured identity",
            ),
            progress: rotation_debt::RecoveryProgress::default(),
        });
    }
    validate_preparation_cache_binding_for_recovery(root_binding).map_err(|source| {
        rotation_debt::RecoveryError {
            source,
            progress: rotation_debt::RecoveryProgress::default(),
        }
    })?;
    // Recovery unlinks single control files (intent, proof, scratch,
    // completed witness) between its tree removals, outside the pacer's
    // per-unlink gate, in a crash-safe sequence that must not fail half-way
    // for a busy slot. So the unattended worker pins the host deleter slot
    // for the whole step, waiting as briefly as one deletion does; when
    // another repository's worker keeps it, the step is left for the next
    // pass as an unfinished, counted outcome, never a recovery error.
    // Foreground callers have no pacer and are not serialised, as before.
    let Some(_host_slot) = crate::gc::unattended_pacing::pin_host_deleter_slot_briefly() else {
        crate::phase_telemetry::add(
            "preparation_rotation_recovery_host_deleter_busy",
            Duration::ZERO,
        );
        return Ok(rotation_debt::RecoveryProgress::default());
    };
    rotation_debt::recover_with_journal_and_root_guard(
        cache_root,
        resource_db_path,
        repository,
        deadline,
        || validate_preparation_cache_binding_for_recovery(root_binding),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn recover_rotation_debt_for_cache_sweep_with_binding(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    _resource_db_path: &Path,
    repository: &str,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    deadline: Instant,
) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError> {
    if !preparation_cache_root_identity_matches(cache_root, expected_root_identity) {
        return Err(rotation_debt::RecoveryError {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "preparation-cache root differs from the broker's captured identity",
            ),
            progress: rotation_debt::RecoveryProgress::default(),
        });
    }
    validate_preparation_cache_binding_for_recovery(root_binding).map_err(|source| {
        rotation_debt::RecoveryError {
            source,
            progress: rotation_debt::RecoveryProgress::default(),
        }
    })?;
    rotation_debt::recover_with_root_guard(cache_root, repository, deadline, || {
        validate_preparation_cache_binding_for_recovery(root_binding)
    })
}

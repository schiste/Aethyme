//! Entry points that admit a producer into a build directory.

use super::*;

/// Begin a protocol-aware producer lifetime for one canonical checkout.
/// Session IDs are evidence in the marker, not part of the lock key: distinct
/// broker sessions that name the same checkout contend on the same inode.
///
/// On non-Unix targets, `ProtocolUnavailable` is a permanent target-level
/// lane: callers may continue ordinary work only while every reclaimer remains
/// blocked. On Unix, an error means admission failed and the caller must not
/// dispatch the managed command.
pub(crate) fn begin_artifact_use(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
) -> io::Result<ArtifactUseAdmission> {
    begin_artifact_use_with_layout_wait(
        primary_root,
        checkout_root,
        session_id,
        invocation_id,
        ARTIFACT_LAYOUT_LOCK_WAIT,
    )
}

/// Begin a producer without waiting for another process to initialize the
/// marker layout. Gate admission calls this while holding the brief lifecycle
/// claim, so contention must refuse before dispatch instead of holding that
/// claim while polling.
pub(crate) fn begin_artifact_use_nonblocking(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
) -> io::Result<ArtifactUseAdmission> {
    begin_artifact_use_with_layout_wait(
        primary_root,
        checkout_root,
        session_id,
        invocation_id,
        Duration::ZERO,
    )
}

/// Build a unique bounded identifier for one caller invocation. Session zero
/// represents a gate run without a broker session; it does not affect the
/// canonical-checkout lock key.
pub(crate) fn invocation_id(kind: &str, session_id: i64) -> String {
    format!("{kind}:{session_id}:{}", next_nonce())
}

/// Reserve a canonical checkout while the current broker process performs
/// synchronous managed work. Any dispatched child must use
/// `begin_artifact_use` separately so its durable marker survives broker
/// process death. The nonblocking shared-lock attempt keeps foreground work
/// bounded when a future reclaimer is active.
pub(crate) fn begin_artifact_use_scope(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseScopeAdmission> {
    if !cfg!(unix) {
        return Ok(ArtifactUseScopeAdmission::ProtocolUnavailable);
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let lock = locations.acquire_shared_checkout_lock(ARTIFACT_LAYOUT_LOCK_WAIT)?;
    locations.require_unchanged()?;
    Ok(ArtifactUseScopeAdmission::Admitted(ArtifactUseScope {
        _lock: lock,
    }))
}

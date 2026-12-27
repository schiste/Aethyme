//! Locks over an installation and the shared runtime.

use super::*;

/// Serialize updater instances that use this version of the installer-managed
/// update path. Keep this lock file in the persistent managed root (not under
/// `versions`, whose contents are pruned after activation) and never unlink it.
pub(super) fn acquire_installation_update_lock(
    receipt: &InstallReceipt,
) -> Result<RuntimeUpdateLock, String> {
    let deadline = Instant::now() + UPDATE_LOCK_WAIT;
    loop {
        if let Some(lock) = try_acquire_installation_update_lock(receipt)? {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "another update holds {}; retry after it finishes",
                receipt.managed_root.join(UPDATE_LOCK_FILENAME).display()
            ));
        }
        thread::sleep(UPDATE_LOCK_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

pub(super) fn try_acquire_installation_update_lock(
    receipt: &InstallReceipt,
) -> Result<Option<RuntimeUpdateLock>, String> {
    receipt.validate().map_err(|error| error.to_string())?;
    RuntimeUpdateLock::try_exclusive(&receipt.managed_root).map_err(|error| {
        format!(
            "acquire update lock {}: {error}",
            receipt.managed_root.join(UPDATE_LOCK_FILENAME).display()
        )
    })
}

pub(super) fn acquire_shared_runtime_update_lock(
    managed_root: &Path,
) -> Result<RuntimeUpdateLock, String> {
    let deadline = Instant::now() + UPDATE_LOCK_WAIT;
    loop {
        if let Some(lock) = RuntimeUpdateLock::try_shared(managed_root)
            .map_err(|error| format!("acquire shared runtime update lock: {error}"))?
        {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "an installer update still holds {}; retry after it finishes",
                managed_root.join(UPDATE_LOCK_FILENAME).display()
            ));
        }
        thread::sleep(UPDATE_LOCK_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

pub(super) fn validate_runtime_identity(identity: &str) -> Result<(), String> {
    if identity.is_empty()
        || identity.len() > 512
        || identity.bytes().any(|byte| byte.is_ascii_control())
        || identity.lines().count() != 1
    {
        return Err("router build identity is invalid or unbounded".into());
    }
    Ok(())
}

//! Re-verifying a claim before reclaiming.

use super::*;

/// How long a tick waits to retake the installer claim after the broker open.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) const RECLAIM_WAIT: Duration = Duration::from_secs(2);

/// Retake `plan`'s installer claim, retrying for up to `wait`, then prove the
/// installed plan still has exactly `bytes` and `verify` accepts it.
pub(super) fn reverify_claim(
    plan: &Plan,
    bytes: &[u8],
    wait: Duration,
    verify: impl FnOnce(&Plan) -> io::Result<()>,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let deadline = std::time::Instant::now() + wait;
    let claim = loop {
        match crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid) {
            Ok(claim) => break claim,
            Err(error) if std::time::Instant::now() >= deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if load(&plan.home, &plan.repository_uuid)?.1 != bytes {
        return Err(invalid(
            "managed GC service plan changed while the broker opened",
        ));
    }
    verify(plan)?;
    Ok(claim)
}

/// Record a tick whose broker open failed. Under a claim `reverify` retook
/// for the unchanged plan, as this generation's last pass; when the plan
/// changed (a refresh published another generation meanwhile) or cannot be
/// re-proven, as the generation-free `last-error.json`, never as a last-pass
/// receipt bound to a plan the directory no longer serves.
pub(super) fn record_open_failure_with(
    plan: &Plan,
    started_at_unix_ms: u64,
    error: &str,
    reverify: impl FnOnce() -> io::Result<crate::file_lock::ExclusiveFileLock>,
) -> io::Result<Option<crate::file_lock::ExclusiveFileLock>> {
    match reverify() {
        Ok(claim) => {
            write_last_pass(plan, started_at_unix_ms, None, Some(error))?;
            Ok(Some(claim))
        }
        Err(refused) => {
            write_tick_failure(
                &plan.home,
                &plan.repository_uuid,
                plan.uid,
                Some(&plan.generation),
                &format!("{error}; the tick then refused: {refused}"),
            )?;
            Ok(None)
        }
    }
}

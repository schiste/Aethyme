//! Find the session for a checkout and record its activity.

use super::*;

/// The broker session owning this checkout, if any.
///
/// An agent working in the main checkout, or in a worktree the broker
/// does not know, has no session — that is a normal state, not an error,
/// and `SessionStart` turns it into a nudge to register.
///
/// An exact worktree match wins. Otherwise the deepest live session worktree
/// containing `cwd` does, so a hook invoked from a subdirectory of a session
/// worktree (no `--repo`) still finds its session instead of reporting an
/// unregistered checkout.
pub(super) fn current_session(broker: &mut Broker, cwd: &std::path::Path) -> Option<Session> {
    let key = cwd.to_string_lossy().to_string();
    if let Some(found) = broker.store().session_for_worktree(&key).ok().flatten() {
        return Some(found);
    }
    broker
        .store()
        .live_sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| {
            let root = std::path::Path::new(&candidate.worktree_path);
            let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            cwd.starts_with(&root)
        })
        .max_by_key(|candidate| candidate.worktree_path.len())
}

/// Record that the agent did something, in both the places that matter.
///
/// `last_activity_at` is what every liveness and abandonment check reads; the
/// activity interval is what `broker advanced insights` reads to tell working
/// time from elapsed time. `record_session_activity` updates both in one
/// transaction, so the hook — which runs on every agent turn — pays for one
/// write, not two. If recording the interval fails, liveness is still updated
/// on its own: the telemetry tables must never be what makes a live session
/// look abandoned.
///
/// Ordinary storage failures are warned about and swallowed: activity telemetry
/// must not stop the agent from working. A missing or closed session is returned
/// to admission hooks so they can refuse a new turn on a session that retired.
pub(super) fn touch(
    broker: &mut Broker,
    session: Option<&Session>,
) -> Result<(), crate::BrokerError> {
    let Some(session) = session else {
        return Ok(());
    };
    let now = now_ms();
    match broker.store().record_session_activity(session.id, now) {
        Ok(_) => Ok(()),
        Err(error @ crate::BrokerError::SessionNotFound(_))
        | Err(error @ crate::BrokerError::SessionNotOpen(_)) => Err(error),
        Err(error) => {
            crate::warn_unrecorded::<(), _>("record the session activity interval", Err(error));
            match broker.store().touch_session_activity(session.id, now) {
                Ok(()) => Ok(()),
                Err(error @ crate::BrokerError::SessionNotFound(_))
                | Err(error @ crate::BrokerError::SessionNotOpen(_)) => Err(error),
                Err(error) => {
                    crate::warn_unrecorded::<(), _>("record session activity", Err(error));
                    Ok(())
                }
            }
        }
    }
}

/// Resolve the exact registered linked checkout without starting Git.
/// Unsupported layouts and overrides stay on the full hook path.
pub(crate) fn registered_hook_session(
    cwd: &std::path::Path,
) -> Option<(std::path::PathBuf, BrokerStore, Session)> {
    let _span = crate::phase_telemetry::span("hook_registered_snapshot");
    if crate::git::repository_routing_environment_overridden() {
        return None;
    }
    let cwd = cwd.canonicalize().ok()?;
    let common = crate::git::GitRepo::registered_worktree_common_dir(&cwd)?;
    let main = common.parent()?;
    if common.file_name()? != ".git" || main == cwd {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Keep Git's safe-directory handling for checkouts owned by others.
        // SAFETY: geteuid takes no arguments and reads this process's identity.
        let uid = unsafe { libc::geteuid() };
        if [cwd.as_path(), common.as_path(), main]
            .iter()
            .any(|path| std::fs::metadata(path).map_or(true, |metadata| metadata.uid() != uid))
        {
            return None;
        }
    }
    let store = BrokerStore::open_hook_snapshot(main, &common).ok()?;
    let session = store.session_for_worktree(cwd.to_str()?).ok()??;
    Some((main.to_path_buf(), store, session))
}

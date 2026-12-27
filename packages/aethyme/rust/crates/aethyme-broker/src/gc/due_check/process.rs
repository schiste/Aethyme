//! The entry of the detached check process.

use super::*;

/// `gc __check-due <root>`: run the worker admission an open claimed. The
/// open resumes only a confirmed journal, so admission runs exactly once.
pub(crate) fn run_due_check_process(root: &Path) -> Result<(), BrokerOpError> {
    let _git_scope = crate::phase_telemetry::git_caller("due_check");
    let Some(turn) = coordination::wait_turn(root) else {
        return Ok(());
    };
    if turn.is_some() {
        // The parent pinned our cwd. Reject a mount or identity change during
        // a wait, before reopening a repository that may have disappeared.
        if std::env::current_dir().ok().as_deref() != Some(root)
            || std::fs::canonicalize(root).ok().as_deref() != Some(root)
            || crate::host_state::path_is_ephemeral(root)
        {
            coordination::note("binding_changed");
            return Ok(());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let identity =
                |p: &std::path::Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
            if !identity(root).is_some_and(|id| Some(id) == identity(Path::new("."))) {
                coordination::note("binding_changed");
                return Ok(());
            }
        }
    }
    let mut broker = Broker::open_for_cleanup_resolve(root)?;
    if turn.is_some() {
        crate::warn_unrecorded(
            "process queued object maintenance",
            broker.run_queued_repack(),
        );
    }
    broker.maybe_start_artifact_sweep_worker(false)
}

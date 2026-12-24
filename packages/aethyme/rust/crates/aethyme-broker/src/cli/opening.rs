//! Opening the broker for a command.

use super::*;

pub(super) fn open_broker(read_only_snapshot: bool) -> Result<Broker, UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    if read_only_snapshot {
        Ok(Broker::open_snapshot(&cwd)?)
    } else {
        Ok(Broker::open(&cwd)?)
    }
}

pub(super) fn open_broker_for_explicit_worktree_root_recovery() -> Result<Broker, UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    Ok(Broker::open_for_explicit_worktree_root_recovery(&cwd)?)
}

/// Starting or adopting a session is the one useful moment to surface a
/// stale installed broker. The check is advisory and writes to stderr so a
/// `--json` session report remains machine-readable.
pub(super) fn warn_stale_broker_binary(broker: &Broker) {
    broker.warn_base_failure_incidents();
    if let Some(warning) = crate::version::broker_start_warning(broker.main_root()) {
        eprintln!("warning: {warning}");
    }
}

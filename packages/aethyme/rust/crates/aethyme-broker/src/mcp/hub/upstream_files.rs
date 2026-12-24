use super::*;

/// The upstream's log (stderr, and stdout for HTTP servers), truncated past
/// [`LOG_LIMIT`].
pub(super) fn open_upstream_log(hub: &Arc<Hub>, upstream: &Upstream) -> Result<fs::File, String> {
    let log_path = hub
        .config
        .paths
        .directory
        .join(format!("upstream-{}.log", upstream.key_short));
    if fs::metadata(&log_path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
        fs::remove_file(&log_path).map_err(|error| format!("upstream_log:{error}"))?;
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&log_path)
        .map_err(|error| format!("upstream_log:{error}"))
}

/// Record a started upstream so a later hub can stop it if this one dies.
pub(super) fn record_upstream(
    hub: &Arc<Hub>,
    upstream: &Upstream,
    pid: u32,
    generation: u64,
) -> Option<PathBuf> {
    let session = libc::pid_t::try_from(pid)
        .ok()
        // SAFETY: getsid takes no pointers; `pid` is this hub's own child.
        .map(|child_pid| unsafe { libc::getsid(child_pid) })
        .and_then(|session| u32::try_from(session).ok())
        .unwrap_or(0);
    let hub_pid = std::process::id();
    process_start(pid).and_then(|started| {
        write_record(
            &hub.config.paths.directory,
            &format!("{hub_pid}-{}-{generation}", upstream.key_short),
            &UpstreamRecord {
                pid,
                process_group: pid,
                session,
                started,
                owner_pid: hub_pid,
                owner_started: hub.started.clone(),
                build: build_identity(),
            },
        )
        .ok()
    })
}

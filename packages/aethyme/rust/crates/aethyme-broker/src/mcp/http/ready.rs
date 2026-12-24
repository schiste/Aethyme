use super::*;

/// Wait until every listener on `port` is `group`'s own, on loopback.
/// `Err(reason)` when the server exits, listens elsewhere, someone else
/// holds the port, ownership cannot be determined, or time runs out.
pub fn wait_owned(
    port: u16,
    group: u32,
    child: &mut Child,
    within: Duration,
) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("mcp_http_listen_wait");
    wait_owned_within(
        within,
        || listen::check(port, group),
        || {
            child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| status.to_string())
        },
    )
}

/// The polling behind [`wait_owned`]. A listener bound between the two OS
/// snapshots makes one observation inconsistent ([`Listeners::transient`]):
/// that alone is looked at again, at most [`TRANSIENT_RETRIES`] times and
/// within `within`, and the server is used only on a later verified `Ours`.
/// Every other verdict, an unverifiable listing included, refuses at once.
pub(super) fn wait_owned_within(
    within: Duration,
    mut observe: impl FnMut() -> Listeners,
    mut exited: impl FnMut() -> Option<String>,
) -> Result<(), String> {
    let deadline = Instant::now() + within;
    let mut retries = 0;
    loop {
        let verdict = observe();
        match &verdict {
            Listeners::Ours => return Ok(()),
            Listeners::None => {}
            raced if raced.transient() && retries < TRANSIENT_RETRIES => {
                retries += 1;
                crate::phase_telemetry::add("mcp_http_listen_transient_retry", Duration::ZERO);
            }
            refused => return Err(refused.reason().unwrap_or_default()),
        }
        if let Some(status) = exited() {
            return Err(format!("exited_before_listening:{status}"));
        }
        if Instant::now() >= deadline {
            return Err(verdict.reason().unwrap_or_else(|| "listen_timeout".into()));
        }
        thread::sleep(READY_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

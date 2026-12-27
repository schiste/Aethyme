//! What status advises about the service.

use super::*;

/// Set once a scheduling receipt could not be written, or the service's lock
/// file could not be opened, in this process: later `broker status` calls in
/// it neither retry nor spawn.
#[cfg(target_os = "macos")]
pub(super) static SCHEDULE_RECEIPT_UNWRITABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `broker status` on macOS: [`status_service_check`] with this process's
/// executable as the running router and the detached refresh as the start.
/// The background refresh is `<running> broker gc service status --json` in
/// `repository`, in its own process group with no stdio and the tick
/// variables removed. Not started from an App Sandbox process
/// (`APP_SANDBOX_CONTAINER_ID` set), which could not reach launchd; other
/// sandboxes are not cheaply knowable and are bounded by the backoff.
#[cfg(target_os = "macos")]
pub(crate) fn status_service_advice(
    home: &Path,
    uuid: &str,
    uid: u32,
    repository: &Path,
    outcome_evidence: bool,
    may_repair: bool,
) -> Option<RepairAdvice> {
    use std::os::unix::process::CommandExt as _;
    use std::sync::atomic::Ordering;
    let running = || {
        if !may_repair {
            return Err(ServiceCheck::ReadOnly);
        }
        if SCHEDULE_RECEIPT_UNWRITABLE.load(Ordering::Relaxed) {
            return Err(ServiceCheck::Latched);
        }
        if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
            return Err(ServiceCheck::Sandboxed);
        }
        std::env::current_exe().map_err(|_| ServiceCheck::RunningUnknown)
    };
    let start = |running: &Path| -> io::Result<()> {
        let mut command = std::process::Command::new(running);
        command
            .args(["broker", "gc", "service", "status", "--json"])
            .current_dir(repository)
            .env_remove(SERVICE_ENV_UUID)
            .env_remove(SERVICE_ENV_GENERATION)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let mut child = command.spawn()?;
        // Reap it whenever it ends; a short-lived caller exits first.
        std::thread::spawn(move || {
            if child.wait().is_err() {
                crate::phase_telemetry::add("gc_service_refresh_reap_failed", Duration::ZERO);
            }
        });
        Ok(())
    };
    let (check, advice) = status_service_check(
        home,
        uuid,
        uid,
        running,
        now_unix_ms().unwrap_or(0),
        start,
        outcome_evidence,
    );
    if matches!(
        check,
        ServiceCheck::Refresh(
            ScheduledRefresh::ReceiptUnwritable | ScheduledRefresh::LockUnavailable
        )
    ) {
        SCHEDULE_RECEIPT_UNWRITABLE.store(true, Ordering::Relaxed);
    }
    advice
}

/// Whether this repository's scheduled GC service is installed (its plan and
/// unit are recorded) and finished a sweep pass within `window_ms`, from its
/// files only (no launchctl).
#[cfg(target_os = "macos")]
pub(crate) fn sweeping_within(home: &Path, uuid: &str, uid: u32, window_ms: u64) -> bool {
    let Ok(record) = read_record(home, uuid, uid) else {
        return false;
    };
    if record.plan_bytes.is_none() || !record.unit_present {
        return false;
    }
    let (_, last_pass) = tick_timestamps(&record.directory, uid);
    match (last_pass, now_unix_ms().ok()) {
        (Some(pass), Some(now)) => now.saturating_sub(pass) <= window_ms,
        _ => false,
    }
}

/// How recent a finished sweep pass must be for the service to count as
/// running: two of its intervals.
#[cfg(target_os = "macos")]
pub(crate) const SWEEP_RECENT_WINDOW_MS: u64 = 2 * SERVICE_INTERVAL_SECONDS * 1000;

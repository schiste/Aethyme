//! Recording a tick's start and failure.

use super::*;

/// Record why a managed tick refused to run, beside `last-pass.json`, so a
/// failing service is not silent (its output goes to /dev/null).
#[cfg(target_os = "macos")]
pub(crate) fn record_tick_failure(error: &str) {
    let Ok(uuid) = std::env::var(SERVICE_ENV_UUID) else {
        return;
    };
    let generation = std::env::var(SERVICE_ENV_GENERATION).ok();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    crate::warn_unrecorded(
        "record the GC service tick failure",
        write_tick_failure(&home, &uuid, uid, generation.as_deref(), error),
    );
}

/// Record that a managed tick started, before it touches the repository or
/// its pool volumes, so a tick that then blocks is visible (its output goes
/// to /dev/null and it may never get to write a pass or an error).
#[cfg(target_os = "macos")]
pub(crate) fn record_tick_started() {
    let Ok(uuid) = std::env::var(SERVICE_ENV_UUID) else {
        return;
    };
    let generation = std::env::var(SERVICE_ENV_GENERATION).ok();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    crate::warn_unrecorded(
        "record the GC service tick start",
        write_tick_started(
            &home,
            &uuid,
            uid,
            generation.as_deref(),
            std::process::id(),
            crate::session_holder::own_start_epoch_ms(),
        ),
    );
}

pub(super) fn write_tick_started(
    home: &Path,
    uuid: &str,
    uid: u32,
    generation: Option<&str>,
    pid: u32,
    process_started_at_unix_ms: Option<i64>,
) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let home = absolute_directory(home)?;
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let receipt = json!({
        "schema": STARTED_SCHEMA,
        "repository_uuid": uuid,
        "generation": generation.filter(|value| valid_hex_digest(value)),
        "pid": pid,
        "process_started_at_unix_ms": process_started_at_unix_ms,
        "started_at_unix_ms": now_unix_ms()?,
    });
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, TICK_STARTED_RECEIPT, &bytes)
}

pub(super) fn write_tick_failure(
    home: &Path,
    uuid: &str,
    uid: u32,
    generation: Option<&str>,
    error: &str,
) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let home = absolute_directory(home)?;
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let receipt = json!({
        "schema": ERROR_SCHEMA,
        "repository_uuid": uuid,
        "generation": generation.filter(|value| valid_hex_digest(value)),
        "observed_at_unix_ms": now_unix_ms()?,
        "error": bounded_error(error),
    });
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    write_bounded_receipt(&directory, "last-error.json", &bytes)?;
    crate::phase_telemetry::add("gc_service_tick_refused", Duration::ZERO);
    Ok(())
}

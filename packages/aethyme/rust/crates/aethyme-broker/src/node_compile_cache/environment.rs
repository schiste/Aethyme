//! The environment a session receives.

use super::*;

/// The variable to set on a command run for `session_id`, or `None` when
/// the repository opted out, its policy was never resolved in this process,
/// the caller already set one, or the directory is unavailable (each
/// counted).
pub(crate) fn environment_for_session(session_id: i64) -> Option<(String, String)> {
    let enabled = ENABLED_FOR_SESSIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id)
        .copied();
    match enabled {
        Some(true) => {}
        Some(false) => {
            crate::phase_telemetry::add("node_compile_cache_opted_out", Duration::ZERO);
            return None;
        }
        None => {
            crate::phase_telemetry::add("node_compile_cache_unresolved", Duration::ZERO);
            return None;
        }
    }
    environment_with(
        std::env::var_os(NODE_COMPILE_CACHE_ENV),
        crate::host_state::default_host_cache_dir(),
        SystemTime::now(),
    )
}

pub(super) fn environment_with(
    inherited: Option<OsString>,
    host_cache: Option<PathBuf>,
    now: SystemTime,
) -> Option<(String, String)> {
    if inherited.is_some_and(|value| !value.is_empty()) {
        crate::phase_telemetry::add("node_compile_cache_caller_set", Duration::ZERO);
        return None;
    }
    let Some(host_cache) = host_cache else {
        crate::phase_telemetry::add("node_compile_cache_no_host_cache", Duration::ZERO);
        return None;
    };
    let directory = cache_directory(&host_cache, now);
    let created = {
        let _span = crate::phase_telemetry::span("node_compile_cache_prepare");
        create_private_directory(&directory)
    };
    if created.is_err() {
        crate::phase_telemetry::add("node_compile_cache_create_failed", Duration::ZERO);
        return None;
    }
    crate::phase_telemetry::add("node_compile_cache_set", Duration::ZERO);
    Some((
        NODE_COMPILE_CACHE_ENV.to_owned(),
        directory.to_string_lossy().into_owned(),
    ))
}

/// Today's subdirectory: a new one each UTC day, so the ledger can evict
/// whole days least recently used first.
pub(super) fn cache_directory(host_cache: &Path, now: SystemTime) -> PathBuf {
    let days = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() / SECONDS_PER_DAY);
    host_cache.join(CACHE_DIRECTORY).join(format!("d{days}"))
}

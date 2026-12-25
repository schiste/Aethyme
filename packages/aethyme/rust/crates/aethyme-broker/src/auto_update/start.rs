//! Deciding whether to start a background check, and starting it.

use super::*;

/// The policy, with the environment, the installation and the claim injected.
pub fn decide(
    opt_out: Option<&str>,
    release_override: Option<&str>,
    method: InstallationMethod,
    claim: impl FnOnce() -> bool,
) -> Result<(), Skip> {
    if opted_out(opt_out) {
        return Err(Skip::OptedOut);
    }
    if release_source_overridden(release_override) {
        return Err(Skip::ReleaseSourceOverride);
    }
    if method != InstallationMethod::Installer {
        return Err(Skip::NotInstallerManaged);
    }
    if !claim() {
        return Err(Skip::RateLimited);
    }
    Ok(())
}

/// Start a background check-and-apply when policy allows, without waiting.
///
/// Called from the session-start hook and from the managed GC service tick, so
/// a machine with agents running or idle both converge. Opening the check as a
/// span records what the decision cost and which way it went.
pub fn maybe_start_background() -> Started {
    let _span = crate::phase_telemetry::span("self_update_decide");
    let Ok(executable) = std::env::current_exe() else {
        return Started::Skipped(Skip::NotInstallerManaged);
    };
    let method = crate::update::detect_installation(&executable).method;
    let now_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    let interval = interval_seconds(std::env::var(INTERVAL_ENVIRONMENT_VARIABLE).ok().as_deref());
    let decision = decide(
        std::env::var(OPT_OUT_ENVIRONMENT_VARIABLE).ok().as_deref(),
        std::env::var(RELEASE_SOURCE_OVERRIDE_VARIABLE)
            .ok()
            .as_deref(),
        method,
        || {
            crate::host_state::default_host_cache_dir().is_some_and(|root| {
                claim_check(&root.join(CLAIM_SUBDIRECTORY), now_unix_ms, interval)
            })
        },
    );
    if let Err(skip) = decision {
        crate::phase_telemetry::add(skip.counter(), std::time::Duration::ZERO);
        return Started::Skipped(skip);
    }
    use std::os::unix::process::CommandExt;
    match Command::new(executable)
        .args(["update", "__auto"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    {
        Ok(_) => Started::Spawned,
        Err(_) => Started::SpawnFailed,
    }
}

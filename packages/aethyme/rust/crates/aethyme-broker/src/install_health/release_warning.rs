//! The newer-release notice and the manifest cache behind it.

use super::*;

/// What to say about a newer release, from the cache only.
///
/// `None` covers every uninteresting case: up to date, no cached answer yet,
/// a downgrade, and an installation whose update path this cannot name.
pub fn cached_release_warning(now_unix_ms: i64) -> Option<String> {
    let Some((plan, fetch)) = update::cached_update_plan(UpdateChannel::Stable, now_unix_ms) else {
        // No plan exists for an Intel Mac once releases stop listing it.
        return crate::intel_mac::cached_notice(now_unix_ms);
    };
    if matches!(
        plan.action,
        UpdateAction::UpToDate | UpdateAction::RefuseDowngrade
    ) {
        return None;
    }
    let command = plan.recommended_command.as_deref()?;
    let age = update_cache::describe_age(fetch.age_seconds);
    Some(format!(
        "Aethyme {} is available; this machine runs {}. Nothing has been changed — run it \
         when you want it: {command} (release information {age}; `aethyme update check \
         --refresh` re-asks)",
        plan.target_version, plan.current_version
    ))
}

/// Warm the manifest cache for the *next* session, in the background.
///
/// The alternative was fetching here, and a `SessionStart` hook that waits on
/// GitHub is a hook that stalls the agent on a slow network and fails on no
/// network. So a cold cache stays silent this time and asks off to the side;
/// by the next session the answer is on disk and free to read.
///
/// This does not weaken `aethyme update`'s rule that nothing installs in the
/// background. What runs detached is `update check`, which downloads a manifest
/// and prints a verdict. Nothing it does can change a binary.
pub(super) fn prime_release_cache(now_unix_ms: i64) {
    let Ok(url) = update::manifest_discovery_url(UpdateChannel::Stable) else {
        return;
    };
    if !update_cache::needs_refresh(&url, now_unix_ms) {
        return;
    }
    // Without this, a machine that is offline retries at every single session
    // start forever, because a failed fetch writes no entry to expire.
    if !update_cache::claim_refresh_attempt(&url, now_unix_ms) {
        return;
    }
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let _ = Command::new(executable)
        .args(["update", "check", "--refresh", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

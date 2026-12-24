//! Resolving an update plan, from the cache or the network.

use super::*;

/// The manifest URL this machine would ask for on `channel`.
///
/// Shared with read-only callers so they can look up the cached answer under
/// exactly the key a real fetch would have written.
pub fn manifest_discovery_url(channel: UpdateChannel) -> Result<String, String> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    resolve_manifest_discovery_url(&base_url, channel)
}

/// Resolve a plan, and report where its manifest came from.
///
/// The fetch travels back with the plan rather than being folded into it: a
/// plan is a statement about versions and a fetch is a statement about
/// freshness, and a caller that prints the first must be able to qualify it
/// with the second.
pub(super) fn resolve_update_plan(
    channel: UpdateChannel,
    refresh: bool,
    version: Option<&str>,
) -> Result<(UpdatePlan, ManifestFetch), String> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    // A pinned version reads that release's own manifest; the channel check
    // in `build_update_plan` still applies to it.
    let discovery_url = match version {
        Some(version) => format!(
            "{}/releases/download/v{version}/release-manifest.json",
            base_url.trim_end_matches('/')
        ),
        None => resolve_manifest_discovery_url(&base_url, channel)?,
    };
    let fetch =
        update_cache::fetch_manifest_cached(&discovery_url, now_unix_ms(), refresh, |url| {
            fetch_bounded(url, MAX_MANIFEST_BYTES)
        })?;
    let manifest_bytes = fetch.bytes.clone();
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    if let Some(version) = version
        && manifest.version != version
    {
        return Err(format!(
            "requested {version} but the release manifest describes {}",
            manifest.version
        ));
    }
    let manifest_url = format!(
        "{}/releases/download/v{}/release-manifest.json",
        base_url.trim_end_matches('/'),
        manifest.version
    );
    let executable = std::env::current_exe().map_err(|error| format!("locate aethyme: {error}"))?;
    let installation = detect_installation(&executable);
    let target = current_release_target().map_err(|error| error.to_string())?;
    let plan = build_update_plan(
        &manifest_bytes,
        channel,
        installation,
        env!("CARGO_PKG_VERSION"),
        target,
        &base_url,
        &manifest_url,
        now_unix_ms(),
    )
    .map_err(|error| error.to_string())?;
    preflight_up_to_date_host_resources(plan.action, || {
        crate::HostResourceCoordinator::open_read_only_default().map(|_| ())
    })?;
    Ok((plan, fetch))
}

pub(super) fn preflight_up_to_date_host_resources(
    action: UpdateAction,
    open_read_only: impl FnOnce() -> Result<(), crate::HostResourceError>,
) -> Result<(), String> {
    if action != UpdateAction::UpToDate {
        return Ok(());
    }

    match open_read_only() {
        Ok(()) | Err(crate::HostResourceError::StateDirectoryUnavailable) => Ok(()),
        Err(error) => Err(format!(
            "cannot report this binary as up to date because its host resource state is not readable: {error}. Check for a compatible release with `aethyme update plan --channel preview` before using broker resource commands; this check is read-only and no migration was attempted."
        )),
    }
}

/// Build a plan from an already-cached manifest, or `None` when none is fresh.
///
/// The read-only counterpart to [`resolve_update_plan`], for callers that must
/// not reach the network: a hook at a turn boundary cannot spend a round trip,
/// and one that failed would either stall the agent or have to swallow the
/// error. This answers from what is already on disk or does not answer.
pub fn cached_update_plan(
    channel: UpdateChannel,
    now_unix_ms: i64,
) -> Option<(UpdatePlan, ManifestFetch)> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    let discovery_url = resolve_manifest_discovery_url(&base_url, channel).ok()?;
    let fetch = update_cache::read_fresh(&discovery_url, now_unix_ms)?;
    let manifest = parse_valid_manifest(&fetch.bytes).ok()?;
    let manifest_url = format!(
        "{}/releases/download/v{}/release-manifest.json",
        base_url.trim_end_matches('/'),
        manifest.version
    );
    let executable = std::env::current_exe().ok()?;
    let installation = detect_installation(&executable);
    let target = current_release_target().ok()?;
    let plan = build_update_plan(
        &fetch.bytes,
        channel,
        installation,
        env!("CARGO_PKG_VERSION"),
        target,
        &base_url,
        &manifest_url,
        now_unix_ms,
    )
    .ok()?;
    Some((plan, fetch))
}

//! Intel Macs get no release build after [`LAST_INTEL_MAC_VERSION`].
//!
//! The target stays known to self-update, so a release that still carries it
//! installs as before. What changes is the answer when a release does not: a
//! reason and a way forward, instead of a missing artifact.

use std::fs;
use std::path::Path;

use crate::update::{UpdateChannel, UpdateError};
use crate::{ReleaseManifest, update_cache};

const INTEL_MAC_TARGET: &str = "x86_64-apple-darwin";
pub(crate) const LAST_INTEL_MAC_VERSION: &str = "0.8.288";
const NOTICE_MARKER: &str = "intel-mac-ended";

/// The error for a release with no artifact for `target`.
pub(crate) fn missing_artifact(target: &str, version: &str) -> UpdateError {
    if target != INTEL_MAC_TARGET {
        return UpdateError::UnsupportedTarget(target.to_string());
    }
    UpdateError::IntelMacEnded(format!(
        "Aethyme {version} has no build for Intel Macs: {LAST_INTEL_MAC_VERSION} is the last \
         version with one. The installed version keeps working. To run a newer one, build from \
         source in a clone of https://github.com/schiste/Aethyme: `cargo install --locked --path \
         packages/aethyme/rust/crates/aethyme-cli && cargo install --locked --path \
         packages/aethyme/rust/crates/aethyme-engine`"
    ))
}

/// [`notice_once`] for this machine, from the cached manifest only.
pub(crate) fn cached_notice(now_unix_ms: i64) -> Option<String> {
    let url = crate::update::manifest_discovery_url(UpdateChannel::Stable).ok()?;
    let fetch = update_cache::read_fresh(&url, now_unix_ms)?;
    let manifest: ReleaseManifest = serde_json::from_slice(&fetch.bytes).ok()?;
    manifest.validate().ok()?;
    notice_once(
        &manifest,
        crate::update::current_release_target().ok()?,
        env!("CARGO_PKG_VERSION"),
        &crate::host_state::default_host_cache_dir()?,
    )
}

/// Say once per machine that newer releases have no Intel Mac build. An update
/// notice repeated every session could never be followed.
fn notice_once(
    manifest: &ReleaseManifest,
    target: &str,
    current_version: &str,
    state_dir: &Path,
) -> Option<String> {
    let newer = semver::Version::parse(&manifest.version).ok()?
        > semver::Version::parse(current_version).ok()?;
    if !newer || target != INTEL_MAC_TARGET || manifest.artifact_for_target(target).is_some() {
        return None;
    }
    fs::create_dir_all(state_dir).ok()?;
    // `create_new` fails once the notice was given, and keeps it to one of two
    // sessions starting together. An unwritable directory stays silent.
    fs::File::create_new(state_dir.join(NOTICE_MARKER)).ok()?;
    Some(missing_artifact(target, &manifest.version).to_string())
}

#[cfg(test)]
mod tests;

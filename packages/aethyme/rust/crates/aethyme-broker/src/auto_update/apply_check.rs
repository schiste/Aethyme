//! What the detached apply checks before installing.

use super::*;

pub fn release_source_overridden(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}

/// What the detached apply checks before it touches the network.
pub fn check_auto_apply(
    release_override: Option<&str>,
    cosign_present: bool,
) -> Result<(), Refusal> {
    if release_source_overridden(release_override) {
        return Err(Refusal::ReleaseSourceOverride);
    }
    if !cosign_present {
        return Err(Refusal::Unverified);
    }
    Ok(())
}

/// Whether an apply error is the signature check refusing, as opposed to a
/// download or install failure, so it is counted as a refusal.
pub fn is_unverified_refusal(error: &str) -> bool {
    error.contains("--require-signature needs cosign")
        || error.contains("signature bundle")
        || error.contains("signature verification failed")
        || error.contains("run cosign")
}

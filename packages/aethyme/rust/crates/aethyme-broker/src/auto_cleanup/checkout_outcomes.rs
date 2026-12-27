//! What a report says about one removed or kept checkout.

use super::*;

/// One checkout auto-cleanup removed, with its proof.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoRemovedCheckout {
    pub worktree: String,
    pub sessions: Vec<i64>,
    pub branch: Option<String>,
    pub head: String,
    /// The remote ref the commits were proved against.
    pub contained_in: String,
    /// The upstream commit that contains the head: the ref tip for an
    /// ancestry proof, the landing commit for a content or patch proof.
    pub containing_commit: String,
    /// `ancestry`, `content`, `patch equivalence` or `no net change`.
    pub proof: String,
    /// Bytes the last recorded measurement held for the worktree, when one
    /// exists. Removal does not walk the tree to count them.
    pub bytes: Option<u64>,
    /// Tracked paths already missing when this removal began: an earlier
    /// removal stopped part-way and this one finished it. Every missing file
    /// is in the contained HEAD, so nothing was lost. Absent (0) for an
    /// ordinary removal.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub resumed_interrupted_removal: usize,
    /// The ownership re-proof this removal used because the saved spawn
    /// witness no longer matched exactly: `device_renumber` for a schema-2
    /// witness whose mounts macOS renumbered. Absent for an exact match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_reproof: Option<String>,
}

/// `blockers` without a path inside another listed directory: Git lists a
/// directory holding only files ignored by a pattern, and each of them. Only
/// for reports: a remembered keep's fingerprint needs every listed path.
pub(super) fn outermost_blockers(blockers: &[String]) -> Vec<&str> {
    blockers
        .iter()
        .map(String::as_str)
        .filter(|path| {
            !blockers.iter().any(|listed| {
                listed.ends_with('/') && listed != path && path.starts_with(listed.as_str())
            })
        })
        .collect()
}

fn serialize_outermost_blockers<S: serde::Serializer>(
    blockers: &[String],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serde::Serialize::serialize(&outermost_blockers(blockers), serializer)
}

/// One candidate auto-cleanup kept, and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoKeptCheckout {
    pub worktree: String,
    pub sessions: Vec<i64>,
    pub reason: String,
    /// Machine-readable form of `reason` ([`kept_reason_code`]): stable
    /// across wording changes, so tools can count keeps by cause.
    #[serde(default)]
    pub code: String,
    /// Ignored paths, relative to the checkout, that keep it (code
    /// `ignored_content`). Each is a root Git listed as ignored that no
    /// built-in witness or `[cleanup] regenerable` glob recognises.
    /// Serialized without a path inside a listed directory.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "serialize_outermost_blockers"
    )]
    pub ignored_blockers: Vec<String>,
    /// Set to `device_renumber` when the device-renumber ownership re-proof
    /// was tried for this checkout and refused (code
    /// `ownership_reproof_refused`); the reason names the failed condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_reproof: Option<String>,
    /// With code `gate_running`: which gate witness kept the checkout,
    /// `own_session` (a gate of one of the checkout's own sessions),
    /// `path` (a gate whose recorded checkout is this one, inside it or
    /// contains it) or `unknown_owner` (a gate whose checkout no record
    /// positively identifies). Absent for other codes and for keeps written
    /// before the gate check was narrowed to the checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_keep: Option<String>,
}

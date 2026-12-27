//! What an interrupted deletion leaves recorded.

use super::*;

/// Whether a remembered paused tree may be resumed by path inside `root`.
///
/// The path comes from the broker database, not from a scan, so it is
/// re-proved here before anything is removed, each check on its own:
/// - every component below `root` is a plain name -- no parent or root components --
///   because [`Path::starts_with`] is lexical and `<root>/../elsewhere`
///   passes it;
/// - no component from `root` down is a symlink, so the walk cannot be
///   redirected, and the canonical path stays strictly under the canonical
///   root;
/// - its name is still one the unattended lane may remove. The witness may be
///   gone after a partial removal; the name may not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum InterruptedTreeState {
    Resume,
    Revoked(&'static str),
    Blocked(&'static str),
    Unavailable(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum InterruptedIgnoredDirectoryKind {
    IgnoredDirectoryRoot,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct InterruptedIgnoredDirectory {
    pub(in super::super) kind: InterruptedIgnoredDirectoryKind,
    pub(in super::super) path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct InterruptedIgnoredDirectoryQueue {
    pub(in super::super) version: u32,
    pub(in super::super) paths: Vec<InterruptedIgnoredDirectory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct RevokedInterruptedPath {
    pub(in super::super) path: String,
    pub(in super::super) reason: &'static str,
    pub(in super::super) canonical_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct BlockedInterruptedPath {
    pub(in super::super) path: Option<String>,
    pub(in super::super) reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct ArtifactSweepRemovalProgress {
    pub(in super::super) entries_reclaimed: usize,
    pub(in super::super) observed_logical_file_bytes: u64,
    pub(in super::super) bytes_accounting_complete: bool,
    pub(in super::super) complete: bool,
}

impl ArtifactSweepRemovalProgress {
    pub(in super::super) fn no_work(complete: bool) -> Self {
        Self {
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            bytes_accounting_complete: true,
            complete,
        }
    }
}

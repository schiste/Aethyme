//! Remembered keep verdicts and the small files they are checked against.

use super::*;

/// Names `blocked_by_ignored` lists, most common first.
pub(super) const BLOCKED_BY_IGNORED_LIMIT: usize = 10;

/// One closed checkout the removal lane kept for a reason only a change
/// lifts. Re-examined after seven days, and as soon as its sessions, the
/// cleanup policy or what its code depends on changes: for ignored
/// leftovers, HEAD and the modification time of the checkout root, a
/// blocker or a blocker's parent; for the other codes, the change signal
/// [`fast_judging::keep_memo_entry_holds`] names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct KeepMemoEntry {
    pub(super) head: String,
    pub(super) policy: String,
    pub(super) fingerprint: Vec<String>,
    pub(super) blockers: Vec<String>,
    pub(super) sessions: Vec<i64>,
    pub(super) reason: String,
    pub(super) recorded_at_ms: i64,
    /// The keep code remembered; empty in an entry written before codes
    /// were recorded, which is an `ignored_content` keep.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) code: String,
    /// With code `not_contained`: the remote default branch tip the
    /// containment proof failed against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) upstream: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct KeepMemo {
    pub(super) version: u32,
    pub(super) entries: std::collections::BTreeMap<String, KeepMemoEntry>,
}

pub(super) fn decode_keep_memo(raw: Option<&str>) -> KeepMemo {
    raw.and_then(|raw| serde_json::from_str::<KeepMemo>(raw).ok())
        .filter(|memo| memo.version == KEEP_MEMO_VERSION)
        .unwrap_or(KeepMemo {
            version: KEEP_MEMO_VERSION,
            entries: std::collections::BTreeMap::new(),
        })
}

/// The part of the cleanup policy a keep verdict depends on.
pub(super) fn keep_memo_policy(policy: &AutoCleanupPolicy) -> String {
    format!(
        "strict={};regenerable={:?};keep={:?}",
        policy.strict, policy.regenerable, policy.keep
    )
}

pub(super) fn checkout_head(worktree: &Path) -> Option<String> {
    GitRepo::discover(worktree).ok()?.head_commit().ok()
}

/// The contents of a small regular file, or `None` for anything else: the
/// file is opened without following a symlink and without blocking (a FIFO
/// or device never stalls the pass), then checked to be a regular file of at
/// most 4 KiB.
pub(super) fn read_small_regular_file(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let mut contents = String::new();
    file.take(4096).read_to_string(&mut contents).ok()?;
    Some(contents)
}

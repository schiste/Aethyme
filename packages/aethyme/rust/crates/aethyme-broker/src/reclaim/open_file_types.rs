//! What an open-file listing found.

use super::*;

/// How long after a worktree's Git index last changed its build output is
/// still treated as in use.
///
/// `Active` is ten minutes of hook activity, which an agent thinking through a
/// long change, or a person working in the checkout without the hook, falls
/// outside of. A Git index changes on every `add`, `commit`, `checkout` and
/// index-refreshing `status`, so it is a cheap witness that someone worked
/// here recently whatever the session row says.
pub const RECENT_WORK_WINDOW_MS: i64 = 3 * 3_600_000;

/// Process attribution for one named file from a complete `lsof` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenFileUse {
    pub pid: u32,
    pub command: String,
    pub descriptor: String,
    pub file_type: Option<String>,
    pub path: PathBuf,
}

/// A process-use scan is either complete or explicitly unknown. A partial
/// `lsof` listing must never be treated as an empty listing by a caller that
/// decides whether to delete build output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpenFileSnapshot {
    Complete(Vec<OpenFileUse>),
    Incomplete {
        reason: String,
        observed: Vec<OpenFileUse>,
    },
}

//! Whether a remembered keep verdict still holds.

use super::*;

/// What a remembered keep is checked against: the group as the pass sees it.
pub(crate) struct MemoContext<'a> {
    pub(crate) worktree: &'a Path,
    pub(crate) session_ids: &'a [i64],
    pub(crate) policy: &'a str,
    /// The fetched remote default branch tip this pass proves against.
    pub(crate) upstream_tip: Option<&'a str>,
    /// Whether any automatic removal attempt is recorded for this path.
    pub(crate) removal_attempt_recorded: bool,
    pub(crate) now_ms: i64,
}

/// Whether the remembered keep `entry` still holds: recorded within the
/// re-proof age, for the same sessions and cleanup policy, and nothing its
/// code depends on changed:
///
/// - `ignored_content` (or an entry from before codes were recorded): HEAD
///   and the blocker fingerprint.
/// - `uncommitted_changes`: HEAD, the index, the checkout root, the exclude
///   files and the first changed path with its directory.
/// - `unmarked_tracked_deletions`: the same, and still no removal attempt
///   recorded for the path (one would make the deletions resumable).
/// - `not_contained`: HEAD and the remote default branch tip.
///
/// A hit only ever keeps the checkout; any other code never hits.
pub(crate) fn keep_memo_entry_holds(entry: &KeepMemoEntry, context: &MemoContext<'_>) -> bool {
    if context.now_ms.saturating_sub(entry.recorded_at_ms) >= KEEP_MEMO_MAX_AGE_MS
        || entry.policy != context.policy
        || entry.sessions != context.session_ids
    {
        return false;
    }
    match entry.code.as_str() {
        "" | MEMO_IGNORED => {
            !entry.blockers.is_empty()
                && keep_memo_fingerprint(context.worktree, &entry.blockers) == entry.fingerprint
                && checkout_head_from_files(context.worktree).as_deref()
                    == Some(entry.head.as_str())
        }
        MEMO_UNCOMMITTED | MEMO_UNMARKED_DELETIONS => {
            if entry.code == MEMO_UNMARKED_DELETIONS && context.removal_attempt_recorded {
                return false;
            }
            let Some(first) = changed_path_of(&entry.reason) else {
                return false;
            };
            let Some(signal) = checkout_signal(context.worktree) else {
                return false;
            };
            let mut fingerprint = signal.parts;
            fingerprint.extend(changed_path_parts(context.worktree, first));
            signal.head == entry.head && fingerprint == entry.fingerprint
        }
        MEMO_NOT_CONTAINED => {
            context
                .upstream_tip
                .is_some_and(|tip| entry.upstream.as_deref() == Some(tip))
                && checkout_head_from_files(context.worktree).as_deref()
                    == Some(entry.head.as_str())
        }
        _ => false,
    }
}

/// The memo entry for a checkout the judgment kept with `code` and
/// `reason`, or `None` when it must not be remembered: a code without a
/// change signal, a checkout whose signal moved between `before` (taken
/// before the judgment started at `judged_from_ms`) and now, a changed path
/// modified around the judgment, a removal attempt on record, or no
/// remote default branch tip.
pub(crate) fn keep_memo_entry_for(
    code: &str,
    reason: &str,
    context: &MemoContext<'_>,
    before: Option<&CheckoutSignal>,
    judged_from_ms: i64,
) -> Option<KeepMemoEntry> {
    if !memoised_code(code) {
        return None;
    }
    let before = before?;
    if checkout_signal(context.worktree).as_ref() != Some(before) {
        return None;
    }
    let (fingerprint, upstream) = match code {
        MEMO_NOT_CONTAINED => (Vec::new(), Some(context.upstream_tip?.to_string())),
        _ => {
            if code == MEMO_UNMARKED_DELETIONS && context.removal_attempt_recorded {
                return None;
            }
            let first = changed_path_of(reason)?;
            if changed_path_files(context.worktree, first)
                .iter()
                .any(|path| modified_since(path, judged_from_ms))
            {
                return None;
            }
            let mut fingerprint = before.parts.clone();
            fingerprint.extend(changed_path_parts(context.worktree, first));
            (fingerprint, None)
        }
    };
    Some(KeepMemoEntry {
        head: before.head.clone(),
        policy: context.policy.to_string(),
        fingerprint,
        blockers: Vec::new(),
        sessions: context.session_ids.to_vec(),
        reason: reason.to_string(),
        recorded_at_ms: context.now_ms,
        code: code.to_string(),
        upstream,
    })
}

/// The kept entry a remembered keep reports.
pub(crate) fn remembered_kept(worktree: &str, entry: &KeepMemoEntry) -> AutoKeptCheckout {
    let code = if entry.code.is_empty() {
        MEMO_IGNORED.to_string()
    } else {
        entry.code.clone()
    };
    AutoKeptCheckout {
        worktree: worktree.to_string(),
        sessions: entry.sessions.clone(),
        reason: entry.reason.clone(),
        code,
        ignored_blockers: entry.blockers.clone(),
        ownership_reproof: None,
        gate_keep: None,
    }
}

//! Which keep verdicts may be remembered.

use super::*;

/// Keep codes the memo may remember besides `ignored_content`, each with the
/// change signal that lifts it.
pub(crate) const MEMO_UNCOMMITTED: &str = "uncommitted_changes";

pub(crate) const MEMO_UNMARKED_DELETIONS: &str = "unmarked_tracked_deletions";

pub(crate) const MEMO_NOT_CONTAINED: &str = "not_contained";

pub(crate) const MEMO_IGNORED: &str = "ignored_content";

/// Whether a kept checkout with `code` may be remembered by its change
/// signal (`ignored_content` keeps its own blocker fingerprint).
pub(crate) fn memoised_code(code: &str) -> bool {
    matches!(
        code,
        MEMO_UNCOMMITTED | MEMO_UNMARKED_DELETIONS | MEMO_NOT_CONTAINED
    )
}

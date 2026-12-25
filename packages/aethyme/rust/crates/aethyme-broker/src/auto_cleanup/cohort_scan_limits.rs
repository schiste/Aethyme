//! Page limits of the cohort scan and the hook tests use.

use super::*;

/// Test seam callback for [`AFTER_REMOVAL_COHORT_HOOK`].
#[cfg(test)]
type RemovalCohortHook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    /// Test seam: the retirement lane consumes its whole deadline.
    pub(super) static RETIREMENT_EXHAUSTS_ITS_SHARE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test seam: every landed proof of the oldest-first lap runs out of
    /// budget, as one does when the likely-landed queue spent the pass.
    pub(crate) static LAP_LANDED_PROOF_EXHAUSTS_BUDGET: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test seam: selection consumes its whole deadline after selecting.
    pub(super) static SELECTION_EXHAUSTS_ITS_SHARE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test seam: cohort-index discovery pages of this many sessions, at
    /// most this many pages per refresh call, so a small fixture can stand
    /// in for a lap longer than one call covers.
    pub(super) static COHORT_SCAN_LIMITS: std::cell::Cell<Option<(usize, usize)>> =
        const { std::cell::Cell::new(None) };
    /// Test seam: runs in the removal verdict right after the cohort (and
    /// its ownership re-proof) was built, so a test can change the checkout
    /// before the verdict's own fresh re-check.
    pub(super) static AFTER_REMOVAL_COHORT_HOOK: std::cell::RefCell<Option<RemovalCohortHook>> =
        const { std::cell::RefCell::new(None) };
    /// Test seam: another pass moves the lap cursor while a put-off group
    /// moves it back.
    pub(super) static PUT_OFF_CURSOR_RACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test seam: Git spends time deleting each checkout and then fails to
    /// remove it, as a removal stopped part-way (`ENOTEMPTY`) does.
    pub(crate) static GIT_REMOVAL_FAILS_PART_WAY: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Sessions per cohort-index discovery page.
pub(super) fn cleanup_cohort_scan_page_size() -> usize {
    #[cfg(test)]
    if let Some((page_size, _)) = COHORT_SCAN_LIMITS.with(std::cell::Cell::get) {
        return page_size;
    }
    CLEANUP_COHORT_SCAN_PAGE_SIZE
}

/// Discovery pages one cohort-index refresh call may advance.
pub(super) fn cleanup_cohort_page_cap() -> usize {
    #[cfg(test)]
    if let Some((_, page_cap)) = COHORT_SCAN_LIMITS.with(std::cell::Cell::get) {
        return page_cap;
    }
    CLEANUP_COHORT_UNBOUNDED_PAGE_CAP
}

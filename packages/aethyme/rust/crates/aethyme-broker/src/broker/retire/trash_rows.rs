//! Reading and recording trash rows.

use super::*;

impl Broker {
    /// The trash entries this repository recorded.
    pub(crate) fn checkout_trash_rows(&self) -> crate::checkout_trash::TrashRows {
        self.meta_json(CHECKOUT_RETIREMENT_TRASH_ROWS_KEY)
    }

    /// [`Self::record_checkout_trash_row`], answering a failure as its
    /// counter-safe cause (`cas_exhausted` or `store_error`).
    pub(crate) fn record_checkout_trash_row_cause(
        &self,
        trash_dir: &Path,
        entry: &str,
        row: crate::checkout_trash::TrashRow,
    ) -> Result<(), &'static str> {
        record_checkout_trash_row_classified_in(self.store_ref(), trash_dir, entry, row)
            .map_err(|error| error.cause())
    }

    /// Record a trash entry before the rename (pending).
    pub(crate) fn record_checkout_trash_row(
        &self,
        trash_dir: &Path,
        entry: &str,
        row: crate::checkout_trash::TrashRow,
    ) -> Result<(), String> {
        record_checkout_trash_row_in(self.store_ref(), trash_dir, entry, row)
    }

    /// Move a submit verification slot's worktree into the trash of the
    /// directory holding the slots, with one same-volume rename, and drop its
    /// Git registration; the paced host deleter unlinks it later. True when
    /// moved; false leaves it for Git's removal, as before.
    ///
    /// The slot is broker-created, holds a merge candidate's tree and the
    /// gates' output, and no agent work: nothing in it needs proving before
    /// it goes. Its row is `stripped` (regenerable), recorded for the
    /// submitting session, so it is never read as that session's checkout
    /// being in the trash. A lock someone else placed, environments that
    /// cannot be destroyed, or a refused rename leave it where it is.
    pub(crate) fn trash_verification_slot(&self, slot: &Path, session_id: i64) -> bool {
        self.trash_verification_slot_with_temporary_root(
            slot,
            session_id,
            &std::env::temp_dir().join("aethyme-run"),
        )
    }
}

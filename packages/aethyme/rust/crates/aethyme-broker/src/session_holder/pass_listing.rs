//! Whether the pass holds a complete listing.

use super::*;

impl RecordedHolderProcessTable {
    /// Make sure this pass holds a complete process listing before a close:
    /// `Ok` when it does; `Err(true)` when the listing was refused (a
    /// sandboxed caller), `Err(false)` when it failed or may not be taken now.
    /// A session needing no holder listing (`Unbound`) still gets one taken
    /// here, so a refused pass is known and closes nothing.
    pub(crate) fn require_complete_listing(&mut self, allow_snapshot: bool) -> Result<(), bool> {
        if self.process_listing_denied {
            return Err(true);
        }
        if matches!(self.snapshot, Some(Some(_))) {
            return Ok(());
        }
        if allow_snapshot && (self.snapshot.is_none() || self.process_table_retry_due()) {
            if self.snapshot.is_some() {
                self.snapshot_retries += 1;
            }
            self.snapshot = Some(self.take_process_table());
        }
        match (&self.snapshot, self.process_listing_denied) {
            (_, true) => Err(true),
            (Some(Some(_)), false) => Ok(()),
            _ => Err(false),
        }
    }

    /// Whether this command was refused the process listing. Retirement
    /// judgements in such a command are skipped, not counted holder by
    /// holder as unknown.
    pub(crate) fn process_listing_denied(&self) -> bool {
        self.process_listing_denied
    }

    /// Whether a failed process-table snapshot may be taken again now: the
    /// first retry at once, later ones only once
    /// [`PROCESS_TABLE_RETRY_INTERVAL`] has passed since the last failure,
    /// and never more than [`PROCESS_TABLE_MAX_RETRIES_PER_PASS`] per pass.
    pub(super) fn process_table_retry_due(&self) -> bool {
        self.snapshot_retries < PROCESS_TABLE_MAX_RETRIES_PER_PASS
            && (self.snapshot_retries == 0
                || self
                    .snapshot_failed_at
                    .is_none_or(|failed| failed.elapsed() >= PROCESS_TABLE_RETRY_INTERVAL))
    }
}

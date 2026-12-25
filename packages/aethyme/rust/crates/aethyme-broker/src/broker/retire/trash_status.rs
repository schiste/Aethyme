//! What `broker status` says about the trash and progress.

use super::*;

impl Broker {
    /// The recorded checkout trash in counts: what the paced deleter can
    /// delete now, and what still waits for a confirmation. Metadata reads
    /// only; the reconcile counts are left to the caller.
    pub(crate) fn checkout_trash_backlog_summary(&self) -> crate::CheckoutTrashBacklog {
        let rows = self.checkout_trash_rows();
        let now = crate::clock::epoch_ms();
        let in_use = self
            .checkout_retirement_progress()
            .trash_in_use_entries
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        let deletable = crate::checkout_trash::TrashBacklog::deletable(&rows, &in_use);
        let mut summary = crate::CheckoutTrashBacklog {
            deletable: deletable.entries,
            oldest_deletable_created_ms: deletable.oldest_created_ms,
            ..crate::CheckoutTrashBacklog::default()
        };
        for (name, row) in rows.values().flat_map(|entries| entries.iter()) {
            summary.recorded += 1;
            // A pending row held with a changed identity counts as identity
            // changed, as `broker status` and the drain report count it.
            if row.pending && row.identity_mismatch.is_none() {
                summary.pending += 1;
                if crate::checkout_trash::stale_unconfirmable(name, row, now) {
                    summary.stale_pending += 1;
                }
                continue;
            }
            if !crate::checkout_trash::is_broker_entry_name(name) {
                continue;
            }
            // Entries out of the deletable backlog, each counted once:
            // identity changed, then failing, then in use (the last two
            // only for confirmed entries).
            if let Some(cause) = row.identity_mismatch {
                summary.identity_changed += 1;
                match cause {
                    crate::checkout_trash::IdentityMismatch::DeviceChanged => {
                        summary.identity_changed_device += 1;
                    }
                    crate::checkout_trash::IdentityMismatch::InodeChanged => {
                        summary.identity_changed_inode += 1;
                    }
                    crate::checkout_trash::IdentityMismatch::NotADirectory => {
                        summary.identity_changed_not_a_directory += 1;
                    }
                }
            } else if row.failures >= crate::checkout_trash::TRASH_FAILURE_REPORT_AFTER {
                summary.failing += 1;
            } else if in_use.contains(name) {
                summary.in_use += 1;
            }
        }
        summary
    }

    /// Trash entries marked as present with another identity than
    /// recorded (confirmed ones, and pending ones held with the recorded
    /// inode on another device): trash directory, entry name and why,
    /// oldest first. Metadata reads only.
    pub(crate) fn checkout_trash_identity_changed(
        &self,
    ) -> Vec<(PathBuf, String, crate::checkout_trash::IdentityMismatch)> {
        let mut found = self
            .checkout_trash_rows()
            .into_iter()
            .flat_map(|(dir, entries)| {
                entries.into_iter().filter_map(move |(name, row)| {
                    row.identity_mismatch
                        .map(|cause| (dir.clone(), name, cause))
                })
            })
            .collect::<Vec<_>>();
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    /// Whether a trash row names `session_id`'s checkout itself (a stripped
    /// regenerable directory is not the checkout).
    pub(super) fn checkout_in_trash(&self, session_id: i64) -> bool {
        self.checkout_trash_rows()
            .values()
            .flat_map(|entries| entries.values())
            .any(|row| row.session_id == session_id && !row.stripped)
    }

    /// Progress of the last retirement runs.
    pub(crate) fn checkout_retirement_progress(&self) -> CheckoutRetirementProgress {
        self.meta_json(CHECKOUT_RETIREMENT_PROGRESS_KEY)
    }
}

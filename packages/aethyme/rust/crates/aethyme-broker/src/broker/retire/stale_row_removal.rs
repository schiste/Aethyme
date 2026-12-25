//! Confirming or dropping trash rows whose mover cannot be proven gone.

use super::*;

impl Broker {
    /// Confirm pending trash rows nothing else can confirm (their creator's
    /// start time was unreadable) once they are a day old, when the entry
    /// still has its recorded identity and no open session uses the
    /// session's path: the explicit `gc apply` and `gc sweep` paths (the
    /// latter is also the scheduled GC service's tick). Returns how many
    /// rows this call actually flipped.
    pub(crate) fn confirm_stale_pending_trash_rows(&self) -> usize {
        self.reconcile_stale_pending_trash_rows().confirmed
    }

    /// [`Self::confirm_stale_pending_trash_rows`], also dropping the stale
    /// rows whose entry does not exist in a trash that is present, and
    /// counting why the others stay. Confirmed rows are looked at too: one
    /// whose entry is missing is dropped under the same rule, and one whose
    /// entry exists with another identity is marked
    /// ([`crate::checkout_trash::TrashRow::identity_mismatch`]) so it leaves
    /// the deletable backlog; it is never deleted.
    ///
    /// Dropping a row forgets nothing that exists: the row is written before
    /// the rename, so a pending row with no entry is a rename that never
    /// happened (the mover failed or crashed first; its checkout is still in
    /// the pool and retirement handles it as before) or an entry already
    /// gone, and a confirmed row with no entry is an entry already gone. It
    /// is dropped only when the trash itself is there, private, carrying the
    /// broker's marker and on the device the row recorded, and never created
    /// by the look: an unmounted volume or a cleared temporary directory
    /// keeps its rows. A mover more than a day late that still completes its
    /// rename records its row again when it confirms the move, so that entry
    /// is deleted as usual; only a mover that crashes between the rename and
    /// that record leaves an entry no row names, which the drain reports as
    /// unrecognized and leaves alone.
    ///
    /// First, rows whose trash was mounted again under a new device number
    /// are rebound to it ([`crate::checkout_trash::rebind_rows`]):
    /// confirmed and pending rows alike, only the device changes (a pending
    /// row stays pending), written by the same compare-and-set onto a
    /// stored row unchanged since the look. Nothing is deleted here.
    pub(crate) fn reconcile_stale_pending_trash_rows(&self) -> StaleTrashReconcile {
        use crate::checkout_trash::TrashEntryState;
        let now = crate::clock::epoch_ms();
        let mut outcome = StaleTrashReconcile::default();
        let mut eligible = Vec::new();
        let mut missing = Vec::new();
        let mut marks = Vec::new();
        let all_rows = self.checkout_trash_rows();
        // A remount renumbers a trash's device: rows found again on the new
        // device by name, session and inode are rebound, confirmed and
        // pending alike, each on its own proof.
        let mut rebinds = Vec::new();
        let mut tally = crate::checkout_trash::RebindTally::default();
        for (dir, entries) in &all_rows {
            for (name, device) in crate::checkout_trash::rebind_rows(dir, entries, &mut tally) {
                if let Some(row) = entries.get(&name) {
                    rebinds.push((dir.clone(), name, *row, device));
                }
            }
        }
        outcome.rebind_refused = tally.refused_total();
        outcome.rebind_proven_old_devices_mixed = tally.proven_old_devices_mixed;
        let rebinding = rebinds
            .iter()
            .map(|(dir, name, _, _)| (dir.clone(), name.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        for (dir, entries) in all_rows {
            for (name, row) in entries {
                // Rebound below; looked at as usual by the next pass.
                if rebinding.contains(&(dir.clone(), name.clone())) {
                    continue;
                }
                if !row.pending {
                    if !crate::checkout_trash::is_broker_entry_name(&name) {
                        continue;
                    }
                    match crate::checkout_trash::trash_entry_state(&dir, &name, &row) {
                        TrashEntryState::Matches => {
                            if row.identity_mismatch.is_some() {
                                marks.push((dir.clone(), name, row, None));
                            }
                        }
                        TrashEntryState::Missing => {
                            missing.push((dir.clone(), name, row));
                        }
                        TrashEntryState::Mismatch(cause) => {
                            // Counted from the stored marks by the backlog
                            // summary (`identity_changed`).
                            if row.identity_mismatch != Some(cause) {
                                marks.push((dir.clone(), name, row, Some(cause)));
                            }
                        }
                        TrashEntryState::TrashUnavailable => {}
                    }
                    continue;
                }
                if row.creator_started_ms > 0 {
                    continue;
                }
                if !crate::checkout_trash::stale_unconfirmable(&name, &row, now) {
                    outcome.too_young += 1;
                    continue;
                }
                match crate::checkout_trash::trash_entry_state(&dir, &name, &row) {
                    TrashEntryState::Matches => {}
                    TrashEntryState::Missing => {
                        missing.push((dir.clone(), name, row));
                        continue;
                    }
                    TrashEntryState::Mismatch(_) => {
                        outcome.identity_changed += 1;
                        continue;
                    }
                    TrashEntryState::TrashUnavailable => {
                        outcome.trash_unavailable += 1;
                        continue;
                    }
                }
                let in_use = match self.store_ref().session(row.session_id) {
                    Ok(session) => {
                        session.cleanup_state == crate::SessionCleanupState::Open
                            || self
                                .store_ref()
                                .other_open_session_at_path(row.session_id, &session.worktree_path)
                                .unwrap_or(true)
                    }
                    Err(_) => true,
                };
                if in_use {
                    outcome.session_in_use += 1;
                    continue;
                }
                eligible.push((dir.clone(), name, row));
            }
        }
        if eligible.is_empty() && missing.is_empty() && marks.is_empty() && rebinds.is_empty() {
            return outcome;
        }
        let mut flipped = Vec::new();
        let mut dropped = 0usize;
        let mut confirmed_dropped = 0usize;
        let mut marked = 0usize;
        let mut rebound = 0usize;
        let applied = self.update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                // A retried compare-and-set starts its count again.
                flipped.clear();
                dropped = 0;
                confirmed_dropped = 0;
                marked = 0;
                rebound = 0;
                // Only onto a stored row unchanged since the proof, with
                // the device that proof was taken against.
                for (dir, name, row, device) in &rebinds {
                    if let Some(entries) = rows.get_mut(dir)
                        && crate::checkout_trash::apply_rebind(entries, name, row, *device)
                    {
                        rebound += 1;
                    }
                }
                for (dir, name, row) in &eligible {
                    if let Some(stored) =
                        rows.get_mut(dir).and_then(|entries| entries.get_mut(name))
                        && stored.pending
                        && (stored.device, stored.inode) == (row.device, row.inode)
                    {
                        stored.pending = false;
                        flipped.push(*row);
                    }
                }
                for (dir, name, row) in &missing {
                    if let Some(entries) = rows.get_mut(dir)
                        && entries.get(name).is_some_and(|stored| stored == row)
                    {
                        entries.remove(name);
                        if row.pending {
                            dropped += 1;
                        } else {
                            confirmed_dropped += 1;
                        }
                    }
                }
                for (dir, name, row, cause) in &marks {
                    if let Some(stored) =
                        rows.get_mut(dir).and_then(|entries| entries.get_mut(name))
                        && !stored.pending
                        && (stored.device, stored.inode) == (row.device, row.inode)
                    {
                        stored.identity_mismatch = *cause;
                        marked += 1;
                    }
                }
                rows.retain(|_, entries| !entries.is_empty());
            },
        );
        match applied {
            Ok(()) => {
                for row in flipped.iter().filter(|row| !row.stripped) {
                    self.mark_session_in_set(
                        CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
                        row.session_id,
                        true,
                    );
                }
                outcome.confirmed = flipped.len();
                outcome.dropped_missing = dropped;
                outcome.confirmed_dropped_missing = confirmed_dropped;
                outcome.rebound = rebound;
                for _ in 0..rebound {
                    crate::phase_telemetry::add(
                        "checkout_trash_rebound",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..dropped {
                    crate::phase_telemetry::add(
                        "checkout_trash_stale_missing_rows_dropped",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..confirmed_dropped {
                    crate::phase_telemetry::add(
                        "checkout_trash_confirmed_missing_rows_dropped",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..marked {
                    crate::phase_telemetry::add(
                        "checkout_trash_identity_marks_changed",
                        std::time::Duration::ZERO,
                    );
                }
            }
            Err(error) => {
                crate::warn_unrecorded::<(), _>("confirm stale trash entries", Err(error));
            }
        }
        outcome
    }
}

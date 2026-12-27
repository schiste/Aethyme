//! Judging put-off groups first and noting what stayed.

use super::*;

impl Broker {
    /// Make the next pass judge again the groups (worktree, cursor session
    /// id) whose removal was put off at the last step for a reason that does
    /// not concern the checkout: drop their priority memo entries, and move
    /// the lap cursor back before the first of them the lap already passed.
    pub(super) fn judge_put_off_groups_first(
        &mut self,
        groups: &[(String, i64)],
    ) -> Result<(), BrokerOpError> {
        if groups.is_empty() {
            return Ok(());
        }
        let (mut cursor, mut expected_cursor) = self.auto_cleanup_cursor()?;
        #[cfg(test)]
        if PUT_OFF_CURSOR_RACE.with(std::cell::Cell::get) {
            // Another pass moves the cursor between the read and the write.
            let mut moved = cursor;
            moved.high_water_session_id = moved.high_water_session_id.saturating_add(1);
            let mut raw = expected_cursor.clone();
            self.persist_auto_cleanup_cursor(&moved, &mut raw)?;
        }
        if let Some(first) = groups
            .iter()
            .map(|(_, cursor_session_id)| *cursor_session_id)
            .filter(|id| *id > 0 && *id <= cursor.after_session_id)
            .min()
        {
            cursor.after_session_id = first - 1;
            // Only a hint for ordering: if another pass moved the cursor
            // meanwhile, leave its cursor and count the conflict.
            match self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor) {
                Ok(()) => {}
                Err(BrokerOpError::AutoCleanupCursorChanged) => {
                    crate::phase_telemetry::add(
                        "auto_cleanup_put_off_cursor_conflict",
                        Duration::ZERO,
                    );
                }
                Err(error) => return Err(error),
            }
        }
        let raw = self.store().meta_get(PRIORITY_MEMO_KEY)?;
        let mut memo = PriorityMemo::decode(raw.as_deref());
        let before = memo.entries.len();
        for (worktree, _) in groups {
            memo.entries.remove(worktree);
        }
        if memo.entries.len() != before {
            let text =
                serde_json::to_string(&memo).expect("serializing the priority memo is infallible");
            self.store().meta_set(PRIORITY_MEMO_KEY, &text)?;
        }
        Ok(())
    }

    /// Record, on the priority memo entry of each checkout apply kept, the
    /// keep code it gave, so the record says why a selected priority group was
    /// not removed. The entry already keeps it from being picked first again.
    pub(super) fn note_priority_apply_keeps(
        &mut self,
        report: &AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        if report.kept.is_empty() {
            return Ok(());
        }
        let raw = self.store().meta_get(PRIORITY_MEMO_KEY)?;
        let mut memo = PriorityMemo::decode(raw.as_deref());
        let mut changed = false;
        for kept in &report.kept {
            if let Some(entry) = memo.entries.get_mut(&kept.worktree)
                && entry.outcome == "selected"
                && entry.apply_code.as_deref() != Some(kept.code.as_str())
            {
                entry.apply_code = Some(kept.code.clone());
                changed = true;
            }
        }
        if changed {
            let text =
                serde_json::to_string(&memo).expect("serializing the priority memo is infallible");
            self.store().meta_set(PRIORITY_MEMO_KEY, &text)?;
        }
        Ok(())
    }
}

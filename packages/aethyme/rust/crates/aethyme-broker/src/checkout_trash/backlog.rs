//! What is left to delete.

use super::*;

/// The recorded entries the deleter still has to delete: how many, and when
/// the oldest was moved in (from its name). Unconfirmed rows, entries
/// already reported as failing and entries whose identity changed do not
/// count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TrashBacklog {
    pub(crate) entries: usize,
    pub(crate) oldest_created_ms: Option<i64>,
}

impl TrashBacklog {
    pub(crate) fn of(rows: &TrashRows) -> Self {
        Self::deletable(rows, &std::collections::BTreeSet::new())
    }

    /// The backlog the deleter can work on: as [`Self::of`], also leaving
    /// out the entries the last run passed over because a process still used
    /// them (`in_use`, entry names). An entry held open for days must not
    /// keep the trash behind with nothing deletable.
    pub(crate) fn deletable(rows: &TrashRows, in_use: &std::collections::BTreeSet<String>) -> Self {
        let mut backlog = Self::default();
        for (name, _) in rows
            .values()
            .flat_map(BTreeMap::iter)
            .filter(|(name, row)| {
                !row.pending
                    && row.failures < TRASH_FAILURE_REPORT_AFTER
                    && row.identity_mismatch.is_none()
                    && is_broker_entry_name(name)
                    && !in_use.contains(*name)
            })
        {
            backlog.entries += 1;
            if let Some(created) = entry_created_ms(name) {
                backlog.oldest_created_ms = Some(
                    backlog
                        .oldest_created_ms
                        .map_or(created, |oldest| oldest.min(created)),
                );
            }
        }
        backlog
    }

    pub(crate) fn oldest_age_ms(&self, now_ms: i64) -> Option<i64> {
        self.oldest_created_ms
            .map(|created| now_ms.saturating_sub(created).max(0))
    }

    /// The trash is behind: at least [`TRASH_BACKLOG_ENTRIES`] entries, or
    /// an entry at least [`TRASH_BACKLOG_AGE_MS`] old.
    pub(crate) fn behind(&self, now_ms: i64) -> bool {
        self.entries >= TRASH_BACKLOG_ENTRIES
            || (self.entries > 0
                && self
                    .oldest_age_ms(now_ms)
                    .is_some_and(|age| age >= TRASH_BACKLOG_AGE_MS))
    }
}

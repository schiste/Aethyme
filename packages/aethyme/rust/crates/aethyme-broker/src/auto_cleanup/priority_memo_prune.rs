//! Bounding the priority memo.

use super::*;

impl PriorityMemo {
    pub(super) fn prune(&mut self, now_ms: i64) {
        self.entries.retain(|_, entry| now_ms < entry.retry_at_ms);
        if self.entries.len() > PRIORITY_MEMO_MAX_ENTRIES {
            let mut ages = self
                .entries
                .iter()
                .map(|(path, entry)| (entry.judged_at_ms, path.clone()))
                .collect::<Vec<_>>();
            ages.sort();
            let excess = self.entries.len() - PRIORITY_MEMO_MAX_ENTRIES;
            for (_, path) in ages.into_iter().take(excess) {
                self.entries.remove(&path);
            }
        }
    }
}

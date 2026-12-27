//! Totalling memory by process group.

use super::*;

impl MemorySnapshot {
    /// Footprint total per root, or `None` for a root with any process whose
    /// footprint is unknown. Call only after `totals` accepted the ancestry.
    pub(super) fn footprint_totals(&self, roots: &BTreeSet<i64>) -> BTreeMap<i64, Option<u64>> {
        let mut totals: BTreeMap<i64, Option<u64>> = roots
            .iter()
            .map(|pid| (*pid, self.footprints.as_ref().map(|_| 0)))
            .collect();
        let Some(footprints) = self.footprints.as_ref() else {
            return totals;
        };
        for &pid in self.rows.keys() {
            let mut cursor = pid;
            for _ in 0..=128 {
                if let Some(total) = totals.get_mut(&cursor) {
                    *total = total
                        .zip(footprints.get(&pid).copied())
                        .and_then(|(total, bytes)| total.checked_add(bytes));
                    break;
                }
                let Some(&(parent, _)) = self.rows.get(&cursor) else {
                    break;
                };
                cursor = parent;
            }
        }
        totals
    }

    pub(super) fn totals(&self, roots: &BTreeSet<i64>) -> Option<BTreeMap<i64, u64>> {
        let mut totals: BTreeMap<i64, u64> = roots.iter().map(|pid| (*pid, 0)).collect();
        for (&pid, &(_, rss)) in &self.rows {
            let mut cursor = pid;
            let mut seen = BTreeSet::new();
            for depth in 0..=128 {
                if roots.contains(&cursor) {
                    let total = totals.get_mut(&cursor)?;
                    *total = total.checked_add(rss)?;
                    break;
                }
                if cursor == 0 {
                    break;
                }
                if depth == 128 || !seen.insert(cursor) {
                    return None;
                }
                let Some(&(parent, _)) = self.rows.get(&cursor) else {
                    // An incomplete ancestry cannot establish which owner holds
                    // this RSS, so do not publish partial memory totals.
                    return None;
                };
                cursor = parent;
            }
        }
        Some(totals)
    }
}

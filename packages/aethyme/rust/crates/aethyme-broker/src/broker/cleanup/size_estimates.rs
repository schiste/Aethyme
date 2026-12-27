//! Estimating and recording the size of worktrees.

use super::*;

pub(super) fn worktree_size_estimate(
    path: &Path,
    record_key: &str,
    worktree_present: bool,
    broker_owned: bool,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
    measure: impl FnOnce(&Path) -> Option<crate::disk_headroom::DirectoryUsage>,
) -> (Option<u64>, Option<u64>) {
    if !worktree_present {
        return (Some(0), Some(0));
    }
    if !broker_owned {
        return (None, None);
    }
    if scan.measures() {
        let measured = measure(path);
        if let Some(usage) = measured {
            records.record_usage(record_key, usage.bytes, Some(usage.inodes), now_ms());
        }
        measured
            .map(|usage| (Some(usage.bytes), Some(usage.inodes)))
            .unwrap_or((None, None))
    } else {
        records
            .get(record_key)
            .map(|record| (Some(record.bytes), record.inodes))
            .unwrap_or((None, None))
    }
}

impl Broker {
    /// Measure one directory the broker has never sized, or whose recorded
    /// size has aged out, and write the result down.
    ///
    /// Bounded to one directory and to `routine_size_budget_ms`, because the
    /// caller is a routine check. A measurement that does not finish inside
    /// the budget records nothing: a partial sum written down as a size would
    /// be indistinguishable from a real one afterwards.
    pub(in super::super) fn warm_one_size_record(
        &self,
        plan: &CleanupPlan,
    ) -> Result<(), BrokerOpError> {
        // Status must remain able to report a malformed policy. It uses the
        // conservative defaults for its picture and simply skips warming when
        // the configured warming budget cannot be trusted.
        let Ok(policy) = crate::load_retention_policy(&self.main_root) else {
            return Ok(());
        };
        let mut records = crate::measurement::load_size_records(&self.main_root);
        let paths = size_warm_candidates(plan);
        let ttl_ms = i64::from(policy.size_record_ttl_hours).saturating_mul(3_600_000);
        let Some(path) = records.next_to_measure(&paths, now_ms(), ttl_ms) else {
            return Ok(());
        };
        // No explicit test for `routine_size_budget_ms == 0`: a walk checks the
        // deadline before its first `read_dir`, so a zero budget cannot
        // complete a measurement and nothing is ever recorded. An early return
        // here would say the same thing twice, and only one of the two could
        // be falsified by a test.
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(policy.routine_size_budget_ms);
        let Some(usage) = crate::disk_headroom::directory_usage_bounded(Path::new(&path), deadline)
        else {
            return Ok(());
        };
        records.record_usage(&path, usage.bytes, Some(usage.inodes), now_ms());
        crate::warn_unrecorded(
            "save worktree size records",
            crate::measurement::save_size_records(&self.main_root, &records),
        );
        Ok(())
    }

    pub(in super::super) fn recorded_worktree_inode_summary(
        &self,
        closed_sessions: &[Session],
        deadline: Option<std::time::Instant>,
    ) -> Result<(u64, usize, bool), BrokerOpError> {
        let mut paths = std::collections::BTreeSet::new();
        let live_sessions = self.store.live_sessions()?;
        let total_sessions = live_sessions.len().saturating_add(closed_sessions.len());
        let mut complete = true;
        let mut unmeasured = 0_usize;
        for (index, session) in live_sessions
            .iter()
            .chain(closed_sessions.iter())
            .enumerate()
        {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                unmeasured = unmeasured.saturating_add(total_sessions.saturating_sub(index));
                break;
            }
            if session.origin != SessionOrigin::Spawned {
                continue;
            }
            let path = Path::new(&session.worktree_path);
            if is_real_directory(path) && self.is_broker_owned_worktree(session, path) {
                paths.insert(session.worktree_path.clone());
            }
        }

        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            complete = false;
            unmeasured = unmeasured.saturating_add(paths.len());
            return Ok((0, unmeasured, complete));
        }
        let records = crate::measurement::load_size_records(&self.main_root);
        let mut known = 0_u64;
        let path_count = paths.len();
        for (index, path) in paths.into_iter().enumerate() {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                unmeasured = unmeasured.saturating_add(path_count.saturating_sub(index));
                break;
            }
            match records.get(&path).and_then(|record| record.inodes) {
                Some(inodes) => known = known.saturating_add(inodes),
                None => unmeasured = unmeasured.saturating_add(1),
            }
        }
        Ok((known, unmeasured, complete))
    }
}

pub(super) fn size_warm_candidates(plan: &CleanupPlan) -> Vec<String> {
    plan.worktrees
        .iter()
        .filter(|item| item.worktree_present && item.disposition != CleanupDisposition::UnsafePath)
        .map(|item| item.worktree_path.clone())
        .collect()
}

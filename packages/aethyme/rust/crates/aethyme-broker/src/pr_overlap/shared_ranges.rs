//! Collapse simultaneous local comparisons. A lock conveys no result:
//! the cache still has to match the exact captured head and default.
use super::*;
use crate::file_lock::{ExclusiveFileLock, open_lock_file_nofollow, repository_runtime_lock_path};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Comparisons {
    heads: BTreeMap<String, FileRanges>,
    waited: Duration,
}

impl Comparisons {
    pub(super) fn local(
        &mut self,
        broker: &Broker,
        default: &TrackedDefault,
        pr: &OpenPr,
    ) -> Option<FileRanges> {
        let _scope = crate::phase_telemetry::git_caller("push_overlap");
        let Some(head) = pr.head_oid.as_ref() else {
            return broker.local_pr_ranges(default, pr);
        };
        if let Some(hit) = self.heads.get(head) {
            crate::phase_telemetry::add("push_overlap_same_head", Duration::ZERO);
            return Some(hit.clone());
        }
        if let Some(hit) = broker.cached_ranges(pr, &default.commit) {
            crate::phase_telemetry::add("push_overlap_exact_hit", Duration::ZERO);
            return Some(hit);
        }
        // Bound files per repository and TOTAL wait per push. Collisions only
        // change contention. A failed lock never supplies a cache answer.
        let name = format!("overlap-{}.lock", pr.number.rem_euclid(128));
        let _claim = repository_runtime_lock_path(broker.main_root(), &name)
            .ok()
            .and_then(|path| self.claim(&path));
        if let Some(hit) = broker.cached_ranges(pr, &default.commit) {
            crate::phase_telemetry::add("push_overlap_shared_hit", Duration::ZERO);
            return Some(hit);
        }
        let _span = crate::phase_telemetry::span("push_overlap_local_diff");
        let ranges = broker.local_pr_ranges(default, pr)?;
        if let Ok(text) = serde_json::to_string(&CachedRanges {
            head_oid: head.clone(),
            base_oid: Some(default.commit.clone()),
            ranges: ranges.clone(),
        }) {
            crate::warn_unrecorded(
                "cache a locally verified comparison",
                broker.store_ref().meta_set(&ranges_key(pr.number), &text),
            );
            if self.heads.len() < 16 && text.len() <= 64 * 1024 {
                self.heads.insert(head.clone(), ranges.clone());
            }
        }
        Some(ranges)
    }

    fn claim(&mut self, path: &std::path::Path) -> Option<ExclusiveFileLock> {
        let start = Instant::now();
        let budget = Duration::from_millis(80).saturating_sub(self.waited);
        loop {
            let outcome = open_lock_file_nofollow(path).and_then(ExclusiveFileLock::try_acquire);
            if !matches!(outcome, Ok(None))
                || start.elapsed() >= budget
                || crate::git::active_git_deadline().is_some()
            {
                self.waited += start.elapsed();
                return outcome.ok().flatten();
            }
            std::thread::sleep(
                Duration::from_millis(4).min(budget.saturating_sub(start.elapsed())),
            );
        }
    }
}

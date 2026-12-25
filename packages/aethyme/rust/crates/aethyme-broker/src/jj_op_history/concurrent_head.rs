//! Recording concurrent operation heads.

use super::*;

impl crate::Broker {
    pub(super) fn concurrent_head(&self) -> Option<ConcurrentHead> {
        self.store_ref()
            .meta_get(CONCURRENT_HEAD_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    fn write_concurrent_head(&self, record: &ConcurrentHead) {
        crate::warn_unrecorded(
            "record the JJ concurrent-head outcome",
            serde_json::to_string(record)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(CONCURRENT_HEAD_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
    }

    /// Record a `concurrent_head` and say so loudly: abandons stay off until
    /// the heads are back to one, and `broker status` shows the advice.
    pub(super) fn record_concurrent_head(&self, now: i64) {
        let repository = self.main_root().display().to_string();
        crate::phase_telemetry::add("jj_op_history_concurrent_head", Duration::ZERO);
        eprintln!(
            "warning: a JJ operation landed in {repository} while aethyme trimmed its operation history; run `jj op log` there and check for divergent changes"
        );
        self.write_concurrent_head(&ConcurrentHead {
            at: now,
            repository,
            settled_at: None,
        });
    }

    /// Whether abandoning may proceed: no unsettled `concurrent_head`, or
    /// its heads are back to one (recorded as settled).
    pub(super) fn concurrent_head_settled(&self, now: i64) -> bool {
        let Some(mut record) = self.concurrent_head() else {
            return true;
        };
        if record.settled_at.is_some() {
            return true;
        }
        let repo = self.main_root().join(".jj").join("repo");
        if !matches!(read_heads(&repo), Ok(heads) if heads.len() == 1) {
            return false;
        }
        record.settled_at = Some(now);
        self.write_concurrent_head(&record);
        true
    }
}

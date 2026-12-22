use super::*;

impl Accumulated {
    pub(super) fn thread_key(&mut self, thread_id: ThreadId) -> u64 {
        if let Some(id) = self.thread_ids.get(&thread_id) {
            return *id;
        }
        let id = self.next_thread_id;
        self.next_thread_id = self.next_thread_id.saturating_add(1);
        self.thread_ids.insert(thread_id, id);
        id
    }

    pub(super) fn parent_for_thread(&self, thread_id: u64) -> Option<u64> {
        self.open
            .iter()
            .filter(|(_, span)| span.thread_id == Some(thread_id))
            .max_by_key(|(id, span)| (span.started, **id))
            .map(|(id, _)| *id)
    }

    pub(super) fn add_latency_interval(&mut self, interval: RecordedInterval) {
        if !self.latency_enabled {
            return;
        }
        self.latency_span_count = self.latency_span_count.saturating_add(1);
        if self.latency_intervals.len() >= crate::latency_attribution::MAX_RECORDED_SPANS {
            self.latency_dropped_spans = self.latency_dropped_spans.saturating_add(1);
            return;
        }
        self.latency_intervals.push(interval);
    }
}

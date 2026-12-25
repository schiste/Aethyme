//! What is still open when a command is interrupted.

use super::*;

impl Recorder {
    /// A copy of what accumulated, with every still-open span closed at
    /// `now`, and those open spans from outermost (opened first) to innermost.
    /// For a command interrupted mid-span: its row then carries the time
    /// spent in the span it never left. Waits at most `wait` for the lock,
    /// polling, because the interrupted thread may hold it; `None` when it
    /// stays busy. A poisoned lock still yields its data.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn snapshot_closing_open_spans(
        &self,
        now: Instant,
        wait: Duration,
    ) -> Option<(Recorder, Vec<OpenSpan>)> {
        let deadline = Instant::now() + wait;
        let mut copy = loop {
            match self.0.try_lock() {
                Ok(accumulated) => break accumulated.clone(),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    break poisoned.into_inner().clone();
                }
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(std::sync::TryLockError::WouldBlock) => return None,
            }
        };
        let mut open: Vec<(u64, OpenSpanState)> =
            std::mem::take(&mut copy.open).into_iter().collect();
        open.sort_by_key(|(id, span)| (span.started, *id));
        let open = open
            .into_iter()
            .map(|(id, span)| {
                copy.add(span.name, span.started, now);
                if copy.latency_enabled {
                    copy.latency_censored_spans = copy.latency_censored_spans.saturating_add(1);
                    if let Some(thread_id) = span.thread_id {
                        copy.add_latency_interval(RecordedInterval {
                            name: span.name,
                            started: span.started,
                            ended: now,
                            thread_id,
                            span_id: id,
                            parent_span_id: span.parent_span_id,
                            bucket: span.bucket,
                        });
                    }
                }
                OpenSpan {
                    name: span.name,
                    elapsed: now.saturating_duration_since(span.started),
                }
            })
            .collect();
        Some((Recorder(Arc::new(Mutex::new(copy)), self.1), open))
    }

    /// The spans open right now, outermost first, without closing them.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn open_spans(&self, now: Instant) -> Vec<OpenSpan> {
        let Ok(accumulated) = self.0.try_lock() else {
            return Vec::new();
        };
        let mut open: Vec<_> = accumulated
            .open
            .iter()
            .map(|(id, state)| (*id, *state))
            .collect();
        open.sort_by_key(|(id, state)| (state.started, *id));
        open.into_iter()
            .map(|(_, state)| OpenSpan {
                name: state.name,
                elapsed: now.saturating_duration_since(state.started),
            })
            .collect()
    }
}

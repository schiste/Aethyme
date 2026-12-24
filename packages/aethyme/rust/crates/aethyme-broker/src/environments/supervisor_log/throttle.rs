//! Throttling repeated log lines.

use super::{MAX_TRACKED, Seen, Throttle};
use std::collections::HashMap;
use std::time::Duration;

impl Throttle {
    pub fn new(window: Duration) -> Self {
        Self {
            window_ms: window.as_millis() as i64,
            seen: HashMap::new(),
        }
    }

    /// The lines to write for `line` arriving at `now_ms`: summaries of
    /// lines whose window has closed, then `line` unless it repeats one still
    /// inside its window.
    pub fn admit(&mut self, line: &str, now_ms: i64) -> Vec<String> {
        let mut out = self.expire(now_ms);
        match self.seen.get_mut(line) {
            Some(seen) => seen.suppressed += 1,
            None => {
                if self.seen.len() >= MAX_TRACKED
                    && let Some(oldest) = self
                        .seen
                        .iter()
                        .min_by_key(|(_, seen)| seen.first_at_ms)
                        .map(|(line, _)| line.clone())
                    && let Some(seen) = self.seen.remove(&oldest)
                    && seen.suppressed > 0
                {
                    out.push(self.summary(&oldest, &seen));
                }
                self.seen.insert(
                    line.to_string(),
                    Seen {
                        first_at_ms: now_ms,
                        suppressed: 0,
                    },
                );
                out.push(line.to_string());
            }
        }
        out
    }

    /// Summaries for every line still being counted (at exit).
    pub fn flush(&mut self) -> Vec<String> {
        let mut entries: Vec<(String, Seen)> = self.seen.drain().collect();
        entries.sort_by_key(|(_, seen)| seen.first_at_ms);
        entries
            .iter()
            .filter(|(_, seen)| seen.suppressed > 0)
            .map(|(line, seen)| self.summary(line, seen))
            .collect()
    }
}

//! Summaries and timestamps of throttled lines.

use super::{Seen, Throttle};

impl Throttle {
    pub(super) fn expire(&mut self, now_ms: i64) -> Vec<String> {
        let window = self.window_ms;
        let mut closed: Vec<(String, Seen)> = Vec::new();
        self.seen.retain(|line, seen| {
            if now_ms - seen.first_at_ms < window {
                return true;
            }
            closed.push((
                line.clone(),
                Seen {
                    first_at_ms: seen.first_at_ms,
                    suppressed: seen.suppressed,
                },
            ));
            false
        });
        closed.sort_by_key(|(_, seen)| seen.first_at_ms);
        closed
            .iter()
            .filter(|(_, seen)| seen.suppressed > 0)
            .map(|(line, seen)| self.summary(line, seen))
            .collect()
    }

    pub(super) fn summary(&self, line: &str, seen: &Seen) -> String {
        format!(
            "{line} (repeated {} more time{} in {}m)",
            seen.suppressed,
            if seen.suppressed == 1 { "" } else { "s" },
            (self.window_ms / 60_000).max(1)
        )
    }
}

/// `<RFC 3339 time> <line>`.
pub fn stamp(line: &str, now_ms: i64) -> String {
    format!("{} {line}", crate::cli::insights::timestamp_millis(now_ms))
}

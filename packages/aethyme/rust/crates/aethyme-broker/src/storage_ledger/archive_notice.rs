//! The notice given before an archive expires.

use super::*;

/// How long an archive's expiry is announced before it can be removed.
pub const ARCHIVE_NOTICE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The notice must be published in two passes at least this far apart.
pub const NOTICE_REPEAT: Duration = Duration::from_secs(24 * 60 * 60);

/// An expiry announcement, as published to the summary `broker status`
/// reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub noticed_at_ms: u64,
    pub passes: u32,
    pub last_published_ms: u64,
}

impl Notice {
    pub fn new(now: u64) -> Self {
        Self {
            noticed_at_ms: now,
            passes: 1,
            last_published_ms: now,
        }
    }

    /// Record one more publication (counted once per [`NOTICE_REPEAT`]).
    pub fn publish(&mut self, now: u64) {
        let repeat = u64::try_from(NOTICE_REPEAT.as_millis()).unwrap_or(u64::MAX);
        if now.saturating_sub(self.last_published_ms) >= repeat {
            self.passes = self.passes.saturating_add(1);
            self.last_published_ms = now;
        }
    }

    /// Whether the notice ran its course: a week since first published, in
    /// at least two passes a day or more apart.
    pub fn served(&self, now: u64) -> bool {
        let week = u64::try_from(ARCHIVE_NOTICE.as_millis()).unwrap_or(u64::MAX);
        now.saturating_sub(self.noticed_at_ms) >= week && self.passes >= 2
    }
}

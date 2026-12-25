//! The bounds on one walk.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct Budget {
    pub(super) deadline: Instant,
    pub(super) entries: usize,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Budget {
    /// A caller's deadline is honoured up to `MAX_EXPLICIT_DURATION` (15
    /// minutes): an explicit far deadline gets that long, not the 3 s that
    /// applies when none is named.
    pub(super) fn new(deadline: Option<Instant>) -> Self {
        let now = Instant::now();
        Self {
            deadline: deadline.map_or(now + MAX_DURATION, |deadline| {
                deadline.min(now + MAX_EXPLICIT_DURATION)
            }),
            entries: 0,
        }
    }

    pub(super) fn check(&self) -> Result<(), CacheGcFsError> {
        if Instant::now() >= self.deadline {
            Err(CacheGcFsError::new(
                "deadline_exceeded",
                "environment cache filesystem operation exceeded its bounded deadline",
            ))
        } else {
            Ok(())
        }
    }

    pub(super) fn visit(&mut self) -> Result<(), CacheGcFsError> {
        self.check()?;
        self.entries = self
            .entries
            .checked_add(1)
            .filter(|count| *count <= MAX_ENTRIES)
            .ok_or_else(|| {
                CacheGcFsError::new(
                    "entry_limit",
                    "environment cache filesystem operation exceeded its entry limit",
                )
            })?;
        Ok(())
    }
}

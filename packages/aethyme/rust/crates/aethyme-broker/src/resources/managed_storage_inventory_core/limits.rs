//! The limits of one scan.

use super::*;

impl ScanLimits {
    pub(in crate::resources) fn new(
        max_entries: usize,
        max_depth: usize,
        max_duration: Duration,
    ) -> Result<Self, HostResourceError> {
        if max_entries == 0
            || max_entries > SCAN_MAX_ENTRIES
            || max_depth > SCAN_MAX_DEPTH
            || max_duration.is_zero()
            || max_duration > SCAN_MAX_DURATION
        {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage scan limits must be positive and cannot exceed the established entry, depth, or duration ceilings".into(),
            ));
        }
        Ok(Self {
            max_entries,
            max_depth,
            max_duration,
        })
    }

    pub(in crate::resources) fn existing_owner() -> Self {
        Self::new(SCAN_MAX_ENTRIES, SCAN_MAX_DEPTH, SCAN_MAX_DURATION)
            .expect("established managed-storage scan limits are valid")
    }
}

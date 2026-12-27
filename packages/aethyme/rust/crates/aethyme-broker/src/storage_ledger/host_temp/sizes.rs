//! Remembered entry sizes.

use super::*;

/// One entry's last measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct EntrySize {
    pub(super) bytes: u64,
    pub(super) measured_at_ms: u64,
    pub(super) complete: bool,
}

/// Per root path, per entry-name hash.
pub(super) type Sizes = BTreeMap<String, BTreeMap<String, EntrySize>>;

pub(super) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

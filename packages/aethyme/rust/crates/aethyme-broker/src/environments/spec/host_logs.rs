//! Host log retention settings.

use super::HostLogsSpec;

impl HostLogsSpec {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn retention(&self) -> super::super::logs::LogRetention {
        let default = super::super::logs::LogRetention::default();
        super::super::logs::LogRetention {
            max_bytes: self
                .max_bytes
                .map_or(default.max_bytes, |bytes| bytes.max(Self::MIN_BYTES)),
            keep: self.keep.unwrap_or(default.keep).min(100),
        }
    }
}

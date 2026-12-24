//! Default health timing and port range.

use super::{DEFAULT_PORT_END, DEFAULT_PORT_START, PortRange};

impl Default for PortRange {
    fn default() -> Self {
        Self {
            start: DEFAULT_PORT_START,
            end: DEFAULT_PORT_END,
        }
    }
}

pub(super) fn default_health_timeout() -> u64 {
    60
}

pub(super) fn default_health_interval() -> u64 {
    500
}

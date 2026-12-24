//! A load sample.

use super::*;

/// One reading of the host's load.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LoadSample {
    pub load_1m: f64,
    pub cpus: i64,
}

impl LoadSample {
    pub(super) fn per_cpu(self) -> f64 {
        self.load_1m / self.cpus.max(1) as f64
    }
}

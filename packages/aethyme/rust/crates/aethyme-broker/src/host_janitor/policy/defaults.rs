//! The built-in policy.

use super::*;

impl Default for Policy {
    fn default() -> Self {
        Self::from_file(ConfigFile::default()).expect("defaults are valid")
    }
}

/// The legacy script's tier 0 values, unchanged.
pub(super) const TIER0: Ages = Ages {
    cache_days: 30,
    scratch_idle_hours: 72,
    task_output_days: 7,
    derived_data_days: 14,
    cargo_days: 60,
    toolchain_days: 14,
};

pub(super) fn tier1_defaults() -> TierAges {
    TierAges {
        cache_days: Some(3),
        scratch_idle_hours: Some(12),
        derived_data_days: Some(1),
        toolchain_days: Some(3),
        ..TierAges::default()
    }
}

pub(super) fn tier2_defaults() -> TierAges {
    TierAges {
        scratch_idle_hours: Some(3),
        ..TierAges::default()
    }
}

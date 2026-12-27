//! Laying configuration over the defaults.

use super::*;

/// `over` overrides `base` field by field.
pub(super) fn layer(base: TierAges, over: TierAges) -> TierAges {
    TierAges {
        cache_days: over.cache_days.or(base.cache_days),
        scratch_idle_hours: over.scratch_idle_hours.or(base.scratch_idle_hours),
        task_output_days: over.task_output_days.or(base.task_output_days),
        derived_data_days: over.derived_data_days.or(base.derived_data_days),
        cargo_days: over.cargo_days.or(base.cargo_days),
        toolchain_days: over.toolchain_days.or(base.toolchain_days),
    }
}

/// A tier never keeps longer than a milder tier: each value is the minimum
/// of its own and the milder tier's.
pub(super) fn tighten(milder: Ages, own: TierAges) -> Ages {
    let pick = |own: Option<u64>, milder: u64| own.map_or(milder, |value| value.min(milder));
    Ages {
        cache_days: pick(own.cache_days, milder.cache_days),
        scratch_idle_hours: pick(own.scratch_idle_hours, milder.scratch_idle_hours),
        task_output_days: pick(own.task_output_days, milder.task_output_days),
        derived_data_days: pick(own.derived_data_days, milder.derived_data_days),
        cargo_days: pick(own.cargo_days, milder.cargo_days),
        toolchain_days: pick(own.toolchain_days, milder.toolchain_days),
    }
}

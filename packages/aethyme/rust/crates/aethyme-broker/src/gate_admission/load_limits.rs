//! The load ceiling and the timeout under load.

use super::*;

/// Parse the optional per-gate `max_load_per_cpu` key. Integers are accepted
/// (`max_load_per_cpu = 4`); zero, negative, and non-finite values are not,
/// because a threshold nothing can satisfy would only ever delay the gate.
pub(crate) fn parse_max_load_per_cpu(
    entry: &toml::Value,
    gate: &str,
) -> Result<Option<f64>, GateConfigError> {
    let Some(value) = entry.get("max_load_per_cpu") else {
        return Ok(None);
    };
    let number = value
        .as_float()
        .or_else(|| value.as_integer().map(|integer| integer as f64));
    match number {
        Some(number) if number.is_finite() && number > 0.0 => Ok(Some(number)),
        _ => Err(GateConfigError::Parse(format!(
            "gate {gate:?}: max_load_per_cpu must be a positive number"
        ))),
    }
}

/// The threshold that applies to a gate, or `None` when the gate is not
/// admitted by load.
pub(crate) fn effective_max_load_per_cpu(cost: i64, configured: Option<f64>) -> Option<f64> {
    configured.or((cost >= EXPENSIVE_GATE_MIN_COST).then_some(DEFAULT_MAX_LOAD_PER_CPU))
}

/// Scale a configured deadline in proportion to the load-per-CPU reading
/// captured as the command starts. Only load-admitted gates scale. A missing
/// or invalid measurement preserves the configured deadline, and the hard
/// multiplier ceiling keeps every resulting deadline bounded.
pub(crate) fn timeout_seconds_for_load(
    timeout_seconds: Option<u64>,
    cost: i64,
    configured_max_load_per_cpu: Option<f64>,
    load_1m_start: Option<f64>,
    cpu_count: Option<i64>,
) -> Option<u64> {
    let timeout_seconds = timeout_seconds?;
    let Some(admission_limit) = effective_max_load_per_cpu(cost, configured_max_load_per_cpu)
    else {
        return Some(timeout_seconds);
    };
    let (Some(load_1m), Some(cpu_count)) = (load_1m_start, cpu_count) else {
        return Some(timeout_seconds);
    };
    if !load_1m.is_finite() || load_1m < 0.0 || cpu_count <= 0 {
        return Some(timeout_seconds);
    }

    let multiplier = (load_1m / cpu_count as f64)
        .max(1.0)
        .min(admission_limit.max(1.0))
        .min(MAX_TIMEOUT_LOAD_MULTIPLIER);
    if multiplier <= 1.0 {
        return Some(timeout_seconds);
    }

    // Round up to the next millisecond-equivalent fraction of a second so
    // scaling never produces a deadline shorter than the measured ratio.
    let multiplier_millis = (multiplier * 1_000.0).ceil() as u128;
    let scaled_millis = u128::from(timeout_seconds).saturating_mul(multiplier_millis);
    let scaled_seconds = scaled_millis.saturating_add(999) / 1_000;
    Some(scaled_seconds.min(u128::from(u64::MAX)) as u64)
}

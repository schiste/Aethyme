//! Metrics declared in a hook receipt.

/// The duration metrics a hook reported in its receipt: every numeric value
/// of a top-level `metrics` object, in seconds. Anything else is ignored.
pub fn hook_metrics(receipt: &serde_json::Value) -> Vec<(String, f64)> {
    receipt
        .get("metrics")
        .and_then(serde_json::Value::as_object)
        .map(|metrics| {
            metrics
                .iter()
                .filter(|(name, _)| !name.is_empty())
                .filter_map(|(name, value)| {
                    value
                        .as_f64()
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .map(|v| (name.clone(), v))
                })
                .collect()
        })
        .unwrap_or_default()
}

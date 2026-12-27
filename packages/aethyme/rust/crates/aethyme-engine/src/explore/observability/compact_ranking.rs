//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn compact_ranking_explainability(
    value: &serde_json::Value,
) -> serde_json::Value {
    let mut compact = serde_json::Map::new();
    if let Some(child) = value.get("degraded_ranking_reasons").cloned() {
        compact.insert("degraded_ranking_reasons".to_string(), child);
    }
    if let Some(items) = value
        .get("top_signals_used")
        .and_then(|value| value.as_array())
    {
        compact.insert(
            "top_signals_used".into(),
            compact_signal_items(items, &["signal", "count"]),
        );
    }
    if let Some(items) = value
        .get("top_signals_absent")
        .and_then(|value| value.as_array())
    {
        compact.insert(
            "top_signals_absent".into(),
            compact_signal_items(items, &["signal"]),
        );
    }
    serde_json::Value::Object(compact)
}

pub(in crate::explore) fn compact_signal_items(
    items: &[serde_json::Value],
    keys: &[&str],
) -> serde_json::Value {
    serde_json::Value::Array(
        items
            .iter()
            .take(AGENT_OUTPUT_MAX_SYMBOLS)
            .map(|item| {
                let mut compact = serde_json::Map::new();
                for key in keys {
                    if let Some(child) = item.get(*key).cloned() {
                        compact.insert((*key).to_string(), child);
                    }
                }
                serde_json::Value::Object(compact)
            })
            .collect(),
    )
}

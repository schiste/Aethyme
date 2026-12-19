//! Numeric per-turn receipts only. Never copy a hook payload into the ledger.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const EVENT: &str = "insights.turn.v1";

pub(crate) fn enabled() -> bool {
    std::env::var_os("AETHYME_KNOWLEDGE_M0").as_deref() == Some(std::ffi::OsStr::new("1"))
}

#[derive(Serialize, Deserialize, Default, PartialEq, Eq)]
pub(crate) struct Turn {
    pub attempt: Option<String>,
    pub revision: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub observed_micro_usd: Option<u64>,
    pub estimated_micro_usd: Option<u64>,
}

pub(crate) fn digest(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

impl Turn {
    pub(crate) fn extract(payload: &serde_json::Value, base: Option<&str>) -> Self {
        let usage = &payload["usage"];
        Self {
            attempt: payload["turn_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(digest),
            revision: base.filter(|s| !s.is_empty()).map(digest),
            input_tokens: usage["input_tokens"].as_u64(),
            output_tokens: usage["output_tokens"].as_u64(),
            cached_tokens: usage["cached_tokens"]
                .as_u64()
                .or_else(|| usage["input_tokens_details"]["cached_tokens"].as_u64()),
            observed_micro_usd: usage["observed_micro_usd"].as_u64(),
            estimated_micro_usd: usage["estimated_micro_usd"].as_u64(),
        }
    }
}

pub(crate) fn record(
    store: &mut crate::BrokerStore,
    session: &crate::Session,
    payload: &serde_json::Value,
) {
    let _span = crate::phase_telemetry::span("insights_turn");
    let turn = Turn::extract(payload, session.diff_base.as_deref());
    if let Ok(json) = serde_json::to_string(&turn) {
        crate::warn_unrecorded(
            "record turn receipt",
            store.append_event(EVENT, Some(session.id), Some(&json)),
        );
    }
}

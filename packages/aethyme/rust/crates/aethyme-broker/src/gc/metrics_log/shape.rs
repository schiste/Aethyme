//! Which value the visitor is reading.

use super::*;

/// A command metric row's `ts` read through a full JSON tree: `None` for a
/// line `serde_json::Value` rejects or whose last top-level `ts` is not an
/// `i64`. This was the trim rule until 2026-11-26 and is kept as the oracle
/// [`validated_metric_row_timestamp`] is tested against.
#[cfg(test)]
pub(in super::super) fn metric_row_timestamp(line: &[u8]) -> Option<i64> {
    serde_json::from_slice::<serde_json::Value>(line)
        .ok()
        .and_then(|value| value.get("ts").and_then(serde_json::Value::as_i64))
}

/// Which value a [`JsonShape`] visitor is reading.
#[derive(Clone, Copy)]
pub(in super::super) enum JsonShape {
    /// The whole row: the last top-level `ts` when it is an object.
    Row,
    /// A top-level `ts` value: its `as_i64`.
    Timestamp,
    /// Anything else: validated, nothing kept.
    Any,
}

impl JsonShape {
    /// The `as_i64` of a scalar read in this position.
    pub(in super::super) fn integer(self, value: Option<i64>) -> Option<i64> {
        match self {
            Self::Timestamp => value,
            Self::Row | Self::Any => None,
        }
    }
}

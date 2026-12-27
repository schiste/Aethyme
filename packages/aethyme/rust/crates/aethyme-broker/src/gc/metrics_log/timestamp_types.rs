//! The values a metric row is deserialised into.

use super::*;

/// A command metric row's `ts`, exactly as the full parse (the test oracle
/// `metric_row_timestamp`) reads it, without building the tree: `serde_json`
/// drives the same `deserialize_any` walk it drives for `Value`, so the line
/// is rejected for exactly the same reasons (invalid UTF-8 or a lone
/// surrogate escape in any string or key, an out-of-range number, the
/// nesting limit, trailing characters), and only the last top-level `ts`
/// (the one `Value` keeps) is read, with `as_i64`'s rule: an integer in
/// `i64`, never a float (`-0` included). The workspace builds `serde_json`
/// without `arbitrary_precision` or `raw_value`, the features that would
/// make `Value` treat some keys and numbers specially.
pub(in super::super) fn validated_metric_row_timestamp(line: &[u8]) -> Option<i64> {
    serde_json::from_slice::<MetricRowTimestamp>(line)
        .ok()
        .and_then(|row| row.0)
}

/// The top-level `ts` of a validated metric row (see
/// [`validated_metric_row_timestamp`]).
pub(in super::super) struct MetricRowTimestamp(pub(in super::super) Option<i64>);

impl<'de> serde::Deserialize<'de> for MetricRowTimestamp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(JsonShape::Row)
            .map(MetricRowTimestamp)
    }
}

/// Any JSON value, walked and validated as `Value` would be, keeping nothing.
pub(in super::super) struct AnyJsonValue;

impl<'de> serde::Deserialize<'de> for AnyJsonValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(JsonShape::Any)
            .map(|_| AnyJsonValue)
    }
}

/// The value of a top-level `ts` key: its `as_i64`, once validated.
pub(in super::super) struct TimestampValue(pub(in super::super) Option<i64>);

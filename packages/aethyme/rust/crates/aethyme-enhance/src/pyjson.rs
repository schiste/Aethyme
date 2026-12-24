//! Order-preserving JSON with Python-compatible serialization.
//!
//! The enhance pipeline's byte-parity contract requires re-emitting user
//! JSON (overrides, settings.local.json) exactly as Python's
//! `json.loads` → `json.dumps` round trip does: insertion-ordered
//! objects, `ensure_ascii` escapes, Python `repr` float rendering, and
//! Python's default separators. `serde_json` cannot do this without
//! `preserve_order` (forbidden by the migration decisions), so this is
//! the sanctioned textual/ordered-emission implementation — the same
//! discipline as `aethyme_engine::graph_cli::pretty_json`, extended to
//! parsing.
//!
//! Fidelity notes (all mirroring CPython `json`):
//! - objects keep first-occurrence key positions; duplicate keys replace
//!   the value in place (dict semantics),
//! - integers round-trip as integers (i128; wider literals keep their
//!   digit string verbatim, which is what Python's arbitrary-precision
//!   int repr produces anyway),
//! - floats render via the `repr` shortest-round-trip algorithm with
//!   Python's fixed/exponent threshold (`< 1e16`, `>= 1e-4`),
//! - `NaN`/`Infinity`/`-Infinity` are accepted and re-emitted,
//! - non-ASCII characters escape to `\uXXXX` (surrogate pairs above the
//!   BMP). Lone surrogates in input are rejected (Python tolerates them;
//!   they cannot exist in a Rust `String` — accepted divergence).

use std::fmt::Write as _;

mod access;
mod classify;
mod construct;
mod dump;
mod float_repr;
mod mutate;
mod parse;
mod python_str;

pub use dump::dumps_compact;
pub use dump::dumps_indent2;
use dump::push_item_separator;
use dump::push_newline_indent;
use dump::write_json_string;
pub use float_repr::py_float_repr;
use float_repr::py_json_float;
pub use parse::loads;
use parse::parse_array;
use parse::parse_number;
use parse::parse_object;
use parse::parse_string;
use parse::parse_value;
use parse::skip_ws;
pub use python_str::py_bool;

/// An order-preserving JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i128),
    /// Integer literal too wide for i128, kept verbatim.
    BigInt(String),
    Float(f64),
    Str(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_duplicates_preserve_the_first_key_position() {
        let fields = (0..40)
            .map(|i| format!(r#""item{i}":{i}"#))
            .collect::<Vec<_>>()
            .join(",");
        let object = loads(&format!(r#"{{{fields},"item0":80,"item33":99}}"#)).unwrap();
        let entries = object.as_object().unwrap();
        assert_eq!(entries.len(), 40);
        assert_eq!(entries[0], ("item0".to_owned(), Value::Int(80)));
        assert_eq!(entries[33], ("item33".to_owned(), Value::Int(99)));
    }

    #[test]
    fn parses_and_reemits_ordered_object() {
        let value = loads(r#"{"b": 1, "a": [true, null], "b": 2}"#).unwrap();
        // Duplicate key keeps first position, last value (dict semantics).
        assert_eq!(dumps_compact(&value), r#"{"b": 2, "a": [true, null]}"#);
    }

    #[test]
    fn indent2_matches_python_shapes() {
        let value = loads(r#"{"a": {"b": []}, "c": [1, {"d": "x"}]}"#).unwrap();
        assert_eq!(
            dumps_indent2(&value),
            "{\n  \"a\": {\n    \"b\": []\n  },\n  \"c\": [\n    1,\n    {\n      \"d\": \"x\"\n    }\n  ]\n}"
        );
    }

    #[test]
    fn empty_containers_stay_compact() {
        assert_eq!(dumps_indent2(&loads("{}").unwrap()), "{}");
        assert_eq!(dumps_indent2(&loads("[]").unwrap()), "[]");
    }

    #[test]
    fn escaped_scalars_round_trip_across_all_supplementary_planes() {
        for code in [0x10000, 0x1ffff, 0x20000, 0x30000, 0x10ffff] {
            let value = Value::str(char::from_u32(code).unwrap().to_string());
            assert_eq!(loads(&dumps_compact(&value)).unwrap(), value);
        }
        for invalid in [r#""\u+123""#, r#""\ud800""#, r#""\udc00""#] {
            assert!(loads(invalid).is_err());
        }
    }

    #[test]
    fn strings_escape_like_ensure_ascii() {
        let value = Value::str("é\n\t\"x\"\u{1F600}\u{001B}");
        assert_eq!(
            dumps_compact(&value),
            "\"\\u00e9\\n\\t\\\"x\\\"\\ud83d\\ude00\\u001b\""
        );
    }

    #[test]
    fn float_repr_matches_python() {
        assert_eq!(py_float_repr(100.0), "100.0");
        assert_eq!(py_float_repr(0.5), "0.5");
        assert_eq!(py_float_repr(1e16), "1e+16");
        assert_eq!(py_float_repr(1e-4), "0.0001");
        assert_eq!(py_float_repr(1e-5), "1e-05");
        assert_eq!(py_float_repr(-1753689600.123456), "-1753689600.123456");
        assert_eq!(
            py_float_repr(1.2345678901234567e19),
            "1.2345678901234567e+19"
        );
        assert_eq!(py_float_repr(0.0), "0.0");
    }

    #[test]
    fn numbers_round_trip() {
        let value = loads(r#"[1, -0, 1.50, 1e2, 9999999999999999999999999]"#).unwrap();
        assert_eq!(
            dumps_compact(&value),
            "[1, 0, 1.5, 100.0, 9999999999999999999999999]"
        );
    }

    #[test]
    fn python_constants_accepted() {
        let value = loads("[NaN, Infinity, -Infinity]").unwrap();
        assert_eq!(dumps_compact(&value), "[NaN, Infinity, -Infinity]");
    }

    #[test]
    fn rejects_trailing_data_and_bad_syntax() {
        assert!(loads("{} x").is_err());
        assert!(loads("{'a': 1}").is_err());
        assert!(loads("[1,]").is_err());
        assert!(loads("01").is_err());
    }
}

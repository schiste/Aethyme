//! The parser's entry point and value dispatch.

use super::*;

mod containers;
mod scalars;

pub(in crate::pyjson) use containers::parse_array;
pub(in crate::pyjson) use containers::parse_object;
pub(in crate::pyjson) use scalars::parse_number;
pub(in crate::pyjson) use scalars::parse_string;

// ── parsing ─────────────────────────────────────────────────────────────────

/// Parse strict JSON with CPython `json.loads` semantics (including the
/// non-standard `NaN`/`Infinity` constants Python accepts by default).
pub fn loads(text: &str) -> Result<Value, String> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    skip_ws(bytes, &mut pos);
    let value = parse_value(text, bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos != bytes.len() {
        return Err(format!("Extra data: char {pos}"));
    }
    Ok(value)
}

pub(in crate::pyjson) fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
}

pub(in crate::pyjson) fn parse_value(
    text: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Result<Value, String> {
    let Some(&c) = bytes.get(*pos) else {
        return Err("Expecting value".to_string());
    };
    match c {
        b'{' => parse_object(text, bytes, pos),
        b'[' => parse_array(text, bytes, pos),
        b'"' => parse_string(text, bytes, pos).map(Value::Str),
        b't' => parse_literal(bytes, pos, b"true", Value::Bool(true)),
        b'f' => parse_literal(bytes, pos, b"false", Value::Bool(false)),
        b'n' => parse_literal(bytes, pos, b"null", Value::Null),
        b'N' => parse_literal(bytes, pos, b"NaN", Value::Float(f64::NAN)),
        b'I' => parse_literal(bytes, pos, b"Infinity", Value::Float(f64::INFINITY)),
        b'-' if bytes.get(*pos + 1) == Some(&b'I') => {
            *pos += 1;
            parse_literal(bytes, pos, b"Infinity", Value::Float(f64::NEG_INFINITY))
        }
        b'-' | b'0'..=b'9' => parse_number(text, bytes, pos),
        _ => Err(format!("Expecting value: char {}", *pos)),
    }
}

fn parse_literal(
    bytes: &[u8],
    pos: &mut usize,
    literal: &[u8],
    value: Value,
) -> Result<Value, String> {
    if bytes.len() >= *pos + literal.len() && &bytes[*pos..*pos + literal.len()] == literal {
        *pos += literal.len();
        Ok(value)
    } else {
        Err(format!("Expecting value: char {}", *pos))
    }
}

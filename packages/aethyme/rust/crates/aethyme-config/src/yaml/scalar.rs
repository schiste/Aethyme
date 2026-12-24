//! What a plain scalar means under the YAML 1.2 core schema.

use super::*;

/// YAML 1.2 core-schema integer forms. The noyalib value pass can leave signed
/// radix literals as strings; parse their source spelling here so the loader
/// still preserves their integer meaning and refuses values outside i64.
pub(super) fn parse_core_integer(text: &str) -> CoreInteger {
    let text = strip_node_properties(text).trim();
    let (negative, unsigned) = if let Some(digits) = text.strip_prefix('-') {
        (true, digits)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (radix, digits) = if let Some(digits) = unsigned.strip_prefix("0o") {
        (8, digits)
    } else if let Some(digits) = unsigned.strip_prefix("0x") {
        (16, digits)
    } else {
        (10, unsigned)
    };
    let valid = match radix {
        8 => !digits.is_empty() && digits.bytes().all(|byte| (b'0'..=b'7').contains(&byte)),
        16 => !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
        _ => !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()),
    };
    if !valid {
        return CoreInteger::NotInteger;
    }
    let Ok(magnitude) = u128::from_str_radix(digits, radix) else {
        return CoreInteger::OutOfRange;
    };
    let limit = if negative {
        1_u128 << 63
    } else {
        i64::MAX as u128
    };
    if magnitude > limit {
        return CoreInteger::OutOfRange;
    }
    let integer = if negative && magnitude == (1_u128 << 63) {
        i64::MIN
    } else if negative {
        -(magnitude as i64)
    } else {
        magnitude as i64
    };
    CoreInteger::InRange(integer)
}

fn is_core_integer(text: &str) -> bool {
    !matches!(parse_core_integer(text), CoreInteger::NotInteger)
}

fn is_core_float(text: &str) -> bool {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    if matches!(unsigned, ".inf" | ".Inf" | ".INF") || matches!(text, ".nan" | ".NaN" | ".NAN") {
        return true;
    }
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            (!whole.is_empty() || !fraction.is_empty())
                && whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.bytes().all(|b| b.is_ascii_digit())
                && !(whole.is_empty() && fraction.is_empty())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    let exponent_ok = exponent.is_none_or(|exponent| {
        let digits = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    mantissa_ok && exponent_ok
}

/// What a plain scalar resolves to under the core schema, when not a string.
pub(super) fn plain_scalar_type(text: &str) -> Option<&'static str> {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => Some("null"),
        "true" | "True" | "TRUE" | "false" | "False" | "FALSE" => Some("boolean"),
        _ if is_core_integer(text) => Some("integer"),
        _ if is_core_float(text) => Some("float"),
        _ => None,
    }
}

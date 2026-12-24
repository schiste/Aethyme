//! Python's `repr` of a float.

use super::*;

/// Float rendering inside JSON: Python emits `NaN`/`Infinity` tokens.
pub(in crate::pyjson) fn py_json_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    py_float_repr(f)
}

/// CPython `repr(float)`: shortest round-trip digits, fixed notation for
/// decimal exponents in `[-4, 16)`, exponent notation (2+ digit signed
/// exponent) outside.
pub fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let negative = f < 0.0;
    // Rust's LowerExp is shortest-round-trip: "d[.ddd]e[-]X".
    let formatted = format!("{:e}", f.abs());
    let (mantissa, exp_str) = formatted.split_once('e').expect("LowerExp always has 'e'");
    let exp: i32 = exp_str.parse().expect("exponent is an integer");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let body = if (-4..16).contains(&exp) {
        format_fixed(&digits, exp)
    } else {
        format_exponent(&digits, exp)
    };
    if negative {
        format!("-{body}")
    } else {
        body
    }
}

fn format_fixed(digits: &str, exp: i32) -> String {
    if exp >= 0 {
        let int_len = (exp as usize) + 1;
        if digits.len() <= int_len {
            let mut int_part = digits.to_string();
            int_part.push_str(&"0".repeat(int_len - digits.len()));
            format!("{int_part}.0")
        } else {
            format!("{}.{}", &digits[..int_len], &digits[int_len..])
        }
    } else {
        format!("0.{}{}", "0".repeat((-exp as usize) - 1), digits)
    }
}

fn format_exponent(digits: &str, exp: i32) -> String {
    let mantissa = if digits.len() == 1 {
        digits.to_string()
    } else {
        format!("{}.{}", &digits[..1], &digits[1..])
    };
    if exp < 0 {
        format!("{mantissa}e-{:02}", -exp)
    } else {
        format!("{mantissa}e+{exp:02}")
    }
}

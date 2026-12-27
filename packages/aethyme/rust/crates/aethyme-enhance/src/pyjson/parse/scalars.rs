//! Parsing strings and numbers.

use super::*;

pub(in crate::pyjson) fn parse_string(
    text: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Result<String, String> {
    *pos += 1; // consume '"'
    let mut out = String::new();
    loop {
        let start = *pos;
        // Fast path: run of plain bytes.
        while let Some(&c) = bytes.get(*pos) {
            if c == b'"' || c == b'\\' || c < 0x20 {
                break;
            }
            *pos += 1;
        }
        out.push_str(&text[start..*pos]);
        match bytes.get(*pos) {
            None => return Err("Unterminated string".to_string()),
            Some(&b'"') => {
                *pos += 1;
                return Ok(out);
            }
            Some(&b'\\') => {
                *pos += 1;
                let Some(&esc) = bytes.get(*pos) else {
                    return Err("Unterminated string".to_string());
                };
                *pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hi = parse_hex4(bytes, pos)?;
                        if (0xD800..0xDC00).contains(&hi) {
                            // Try surrogate pair.
                            if bytes.get(*pos) == Some(&b'\\') && bytes.get(*pos + 1) == Some(&b'u')
                            {
                                let save = *pos;
                                *pos += 2;
                                let lo = parse_hex4(bytes, pos)?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    let combined = 0x10000
                                        + (u32::from(hi - 0xD800) << 10)
                                        + u32::from(lo - 0xDC00);
                                    out.push(
                                        char::from_u32(combined).ok_or("Invalid surrogate pair")?,
                                    );
                                    continue;
                                }
                                *pos = save;
                            }
                            return Err("Unpaired surrogate escape".to_string());
                        }
                        if (0xDC00..0xE000).contains(&hi) {
                            return Err("Unpaired surrogate escape".to_string());
                        }
                        out.push(char::from_u32(hi as u32).ok_or("Invalid \\u escape")?);
                    }
                    _ => return Err(format!("Invalid \\escape: char {}", *pos - 1)),
                }
            }
            Some(_) => {
                return Err(format!("Invalid control character: char {}", *pos));
            }
        }
    }
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Result<u16, String> {
    if bytes.len() < *pos + 4 {
        return Err("Invalid \\uXXXX escape".to_string());
    }
    let hex = std::str::from_utf8(&bytes[*pos..*pos + 4]).map_err(|_| "Invalid \\uXXXX escape")?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid \\uXXXX escape".to_string());
    }
    let value = u16::from_str_radix(hex, 16).map_err(|_| "Invalid \\uXXXX escape")?;
    *pos += 4;
    Ok(value)
}

pub(in crate::pyjson) fn parse_number(
    text: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Result<Value, String> {
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    // Integer part: 0 | [1-9][0-9]*
    match bytes.get(*pos) {
        Some(&b'0') => {
            *pos += 1;
        }
        Some(&(b'1'..=b'9')) => {
            while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
                *pos += 1;
            }
        }
        _ => return Err(format!("Expecting value: char {start}")),
    }
    let mut is_float = false;
    if bytes.get(*pos) == Some(&b'.') {
        is_float = true;
        *pos += 1;
        if !matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            return Err(format!("Expecting value: char {start}"));
        }
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(&b'e') | Some(&b'E')) {
        is_float = true;
        *pos += 1;
        if matches!(bytes.get(*pos), Some(&b'+') | Some(&b'-')) {
            *pos += 1;
        }
        if !matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            return Err(format!("Expecting value: char {start}"));
        }
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
    let literal = &text[start..*pos];
    if is_float {
        literal
            .parse::<f64>()
            .map(Value::Float)
            .map_err(|e| e.to_string())
    } else {
        match literal.parse::<i128>() {
            Ok(n) => Ok(Value::Int(n)),
            Err(_) => Ok(Value::BigInt(literal.to_string())),
        }
    }
}

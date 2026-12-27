//! Parsing objects and arrays.

use super::*;

pub(in crate::pyjson) fn parse_object(
    text: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Result<Value, String> {
    *pos += 1; // consume '{'
    let mut entries: Vec<(String, Value)> = Vec::new();
    let mut positions = std::collections::HashMap::<String, usize>::new();
    skip_ws(bytes, pos);
    if bytes.get(*pos) == Some(&b'}') {
        *pos += 1;
        return Ok(Value::Object(entries));
    }
    loop {
        skip_ws(bytes, pos);
        if bytes.get(*pos) != Some(&b'"') {
            return Err(format!(
                "Expecting property name enclosed in double quotes: char {}",
                *pos
            ));
        }
        let key = parse_string(text, bytes, pos)?;
        skip_ws(bytes, pos);
        if bytes.get(*pos) != Some(&b':') {
            return Err(format!("Expecting ':' delimiter: char {}", *pos));
        }
        *pos += 1;
        skip_ws(bytes, pos);
        let value = parse_value(text, bytes, pos)?;
        // dict semantics: duplicate keys replace in place.
        // Avoid allocating an index for small objects. Once the object
        // grows, build the index once and keep the original insertion order.
        if entries.len() == 16 && positions.is_empty() {
            positions.extend(entries.iter().enumerate().map(|(i, (k, _))| (k.clone(), i)));
        }
        let existing = if positions.is_empty() {
            entries.iter().position(|(k, _)| k == &key)
        } else {
            positions.get(&key).copied()
        };
        if let Some(i) = existing {
            entries[i].1 = value;
        } else {
            if !positions.is_empty() {
                positions.insert(key.clone(), entries.len());
            }
            entries.push((key, value));
        }
        skip_ws(bytes, pos);
        match bytes.get(*pos) {
            Some(&b',') => {
                *pos += 1;
            }
            Some(&b'}') => {
                *pos += 1;
                return Ok(Value::Object(entries));
            }
            _ => return Err(format!("Expecting ',' delimiter: char {}", *pos)),
        }
    }
}

pub(in crate::pyjson) fn parse_array(
    text: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Result<Value, String> {
    *pos += 1; // consume '['
    let mut items = Vec::new();
    skip_ws(bytes, pos);
    if bytes.get(*pos) == Some(&b']') {
        *pos += 1;
        return Ok(Value::Array(items));
    }
    loop {
        skip_ws(bytes, pos);
        items.push(parse_value(text, bytes, pos)?);
        skip_ws(bytes, pos);
        match bytes.get(*pos) {
            Some(&b',') => {
                *pos += 1;
            }
            Some(&b']') => {
                *pos += 1;
                return Ok(Value::Array(items));
            }
            _ => return Err(format!("Expecting ',' delimiter: char {}", *pos)),
        }
    }
}

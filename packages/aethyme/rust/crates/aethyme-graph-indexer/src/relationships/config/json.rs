//! JSON scalar values.

use super::*;

#[derive(Clone)]
pub(in crate::relationships) enum JsonKind {
    ObjectStart,
    ObjectEnd,
    ArrayStart,
    ArrayEnd,
    Colon,
    Comma,
    String(String),
    Scalar(String),
}

#[derive(Clone)]
pub(in crate::relationships) struct JsonToken {
    pub(in crate::relationships) kind: JsonKind,
    pub(in crate::relationships) line: u32,
}

pub(in crate::relationships) fn json_scalars(content: &str) -> Vec<ConfigScalar> {
    if serde_json::from_str::<serde_json::Value>(content).is_err() {
        return Vec::new();
    }
    let Some(tokens) = tokenize_json(content) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    let mut path = Vec::new();
    let mut cursor = 0;
    if parse_json_value(&tokens, &mut cursor, &mut path, &mut values) && cursor == tokens.len() {
        values
    } else {
        Vec::new()
    }
}

fn tokenize_json(json: &str) -> Option<Vec<JsonToken>> {
    let bytes = json.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut line = 1_u32;
    while index < bytes.len() {
        match bytes[index] {
            b' ' | b'\t' | b'\r' => index += 1,
            b'\n' => {
                line = line.saturating_add(1);
                index += 1;
            }
            b'{' => {
                tokens.push(JsonToken {
                    kind: JsonKind::ObjectStart,
                    line,
                });
                index += 1;
            }
            b'}' => {
                tokens.push(JsonToken {
                    kind: JsonKind::ObjectEnd,
                    line,
                });
                index += 1;
            }
            b'[' => {
                tokens.push(JsonToken {
                    kind: JsonKind::ArrayStart,
                    line,
                });
                index += 1;
            }
            b']' => {
                tokens.push(JsonToken {
                    kind: JsonKind::ArrayEnd,
                    line,
                });
                index += 1;
            }
            b':' => {
                tokens.push(JsonToken {
                    kind: JsonKind::Colon,
                    line,
                });
                index += 1;
            }
            b',' => {
                tokens.push(JsonToken {
                    kind: JsonKind::Comma,
                    line,
                });
                index += 1;
            }
            b'"' => {
                let start = index;
                let token_line = line;
                index += 1;
                let mut escaped = false;
                while index < bytes.len() {
                    let byte = bytes[index];
                    if byte == b'\n' {
                        line = line.saturating_add(1);
                    }
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == b'"' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                let raw = std::str::from_utf8(&bytes[start..index]).ok()?;
                let value = serde_json::from_str::<String>(raw).ok()?;
                tokens.push(JsonToken {
                    kind: JsonKind::String(value),
                    line: token_line,
                });
            }
            _ => {
                let start = index;
                while index < bytes.len()
                    && !matches!(
                        bytes[index],
                        b' ' | b'\t' | b'\r' | b'\n' | b'{' | b'}' | b'[' | b']' | b':' | b','
                    )
                {
                    index += 1;
                }
                if start == index {
                    return None;
                }
                let value = std::str::from_utf8(&bytes[start..index]).ok()?.to_owned();
                tokens.push(JsonToken {
                    kind: JsonKind::Scalar(value),
                    line,
                });
            }
        }
    }
    Some(tokens)
}

fn parse_json_value(
    tokens: &[JsonToken],
    cursor: &mut usize,
    path: &mut Vec<String>,
    output: &mut Vec<ConfigScalar>,
) -> bool {
    let Some(token) = tokens.get(*cursor) else {
        return false;
    };
    match &token.kind {
        JsonKind::ObjectStart => {
            *cursor += 1;
            if matches!(
                tokens.get(*cursor).map(|item| &item.kind),
                Some(JsonKind::ObjectEnd)
            ) {
                *cursor += 1;
                return true;
            }
            loop {
                let Some(JsonToken {
                    kind: JsonKind::String(key),
                    ..
                }) = tokens.get(*cursor)
                else {
                    return false;
                };
                let key = key.clone();
                *cursor += 1;
                if !matches!(
                    tokens.get(*cursor).map(|item| &item.kind),
                    Some(JsonKind::Colon)
                ) {
                    return false;
                }
                *cursor += 1;
                path.push(key);
                let parsed = parse_json_value(tokens, cursor, path, output);
                path.pop();
                if !parsed {
                    return false;
                }
                match tokens.get(*cursor).map(|item| &item.kind) {
                    Some(JsonKind::Comma) => *cursor += 1,
                    Some(JsonKind::ObjectEnd) => {
                        *cursor += 1;
                        return true;
                    }
                    _ => return false,
                }
            }
        }
        JsonKind::ArrayStart => {
            *cursor += 1;
            if matches!(
                tokens.get(*cursor).map(|item| &item.kind),
                Some(JsonKind::ArrayEnd)
            ) {
                *cursor += 1;
                return true;
            }
            let mut element = 0;
            loop {
                path.push(format!("[{element}]"));
                let parsed = parse_json_value(tokens, cursor, path, output);
                path.pop();
                if !parsed {
                    return false;
                }
                element += 1;
                match tokens.get(*cursor).map(|item| &item.kind) {
                    Some(JsonKind::Comma) => *cursor += 1,
                    Some(JsonKind::ArrayEnd) => {
                        *cursor += 1;
                        return true;
                    }
                    _ => return false,
                }
            }
        }
        JsonKind::String(value) | JsonKind::Scalar(value) => {
            if !path.is_empty() {
                output.push(ConfigScalar {
                    path: path.join("."),
                    value: value.clone(),
                    line: token.line,
                });
            }
            *cursor += 1;
            true
        }
        JsonKind::ObjectEnd | JsonKind::ArrayEnd | JsonKind::Colon | JsonKind::Comma => false,
    }
}

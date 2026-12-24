//! Scanning manifest text.

pub(super) fn find_matching_brace(s: &str) -> Option<usize> {
    let mut depth = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '{' if !in_string => depth += 1,
            '}' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn extract_json_keys(inner: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut remaining = inner;
    while let Some(quote_start) = remaining.find('"') {
        let after_start = &remaining[quote_start + 1..];
        if let Some(quote_end) = after_start.find('"') {
            let key = &after_start[..quote_end];
            keys.push(key.to_string());
            let after_key = &after_start[quote_end + 1..];
            if let Some(colon) = after_key.find(':') {
                remaining = &after_key[colon + 1..];
                if let Some(next_quote) = remaining.find('"') {
                    let after_val_start = &remaining[next_quote + 1..];
                    if let Some(val_end) = after_val_start.find('"') {
                        remaining = &after_val_start[val_end + 1..];
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
        } else {
            break;
        }
    }
    keys
}

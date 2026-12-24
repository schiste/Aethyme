//! Quoted and configured values.

use super::*;

pub(in crate::surface_flow) fn quoted_values(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some((start, quote)) = chars.next() {
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value_start = start + quote.len_utf8();
        let mut escaped = false;
        for (end, ch) in chars.by_ref() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == quote {
                values.push(line[value_start..end].to_string());
                break;
            }
        }
    }
    values
}

pub(in crate::surface_flow) fn first_quoted_value(line: &str) -> Option<String> {
    quoted_values(line).into_iter().next()
}

pub(in crate::surface_flow) fn config_value_after_separator(line: &str) -> Option<String> {
    line.split(['=', ':'])
        .nth(1)
        .map(|value| {
            value
                .trim()
                .trim_matches(',')
                .trim_matches('"')
                .trim_matches('\'')
        })
        .filter(|value| !value.is_empty())
        .map(compact_name)
}

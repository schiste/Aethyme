//! YAML and TOML scalar values.

use super::*;

pub(in crate::relationships) fn yaml_scalars(content: &str) -> Vec<ConfigScalar> {
    let mut values = Vec::new();
    let mut parents: Vec<(usize, String)> = Vec::new();
    for (index, raw) in content.lines().enumerate() {
        let line = strip_config_comment(raw).trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('{') {
            continue;
        }
        let Some((raw_key, raw_value)) = trimmed.split_once(':') else {
            continue;
        };
        let Some(key) = config_key(raw_key) else {
            continue;
        };
        let indent = line.len() - line.trim_start().len();
        while parents.last().is_some_and(|(level, _)| *level >= indent) {
            parents.pop();
        }
        if raw_value.trim().is_empty() {
            parents.push((indent, key));
            continue;
        }
        let Some(value) = simple_config_value(raw_value) else {
            continue;
        };
        let mut path: Vec<&str> = parents.iter().map(|(_, key)| key.as_str()).collect();
        path.push(&key);
        values.push(ConfigScalar {
            path: path.join("."),
            value,
            line: (index + 1) as u32,
        });
    }
    values
}

pub(in crate::relationships) fn toml_scalars(content: &str) -> Vec<ConfigScalar> {
    let mut values = Vec::new();
    let mut section = String::new();
    for (index, raw) in content.lines().enumerate() {
        let line = strip_config_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim()
                .to_owned();
            continue;
        }
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let Some(key) = config_key(raw_key) else {
            continue;
        };
        let Some(value) = simple_config_value(raw_value) else {
            continue;
        };
        let path = if section.is_empty() {
            key
        } else {
            format!("{section}.{key}")
        };
        values.push(ConfigScalar {
            path,
            value,
            line: (index + 1) as u32,
        });
    }
    values
}

fn simple_config_value(raw: &str) -> Option<String> {
    let value = strip_config_comment(raw)
        .trim()
        .trim_end_matches(',')
        .trim();
    if value.is_empty()
        || value.starts_with('[')
        || value.starts_with('{')
        || value == "|"
        || value == ">"
    {
        return None;
    }
    if value.starts_with('"') && value.ends_with('"') {
        return serde_json::from_str::<String>(value).ok();
    }
    if value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2 {
        return Some(value[1..value.len() - 1].replace("''", "'"));
    }
    Some(value.to_owned())
}

fn strip_config_comment(value: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    let mut previous = ' ';
    for (index, character) in value.char_indices() {
        if escaped {
            escaped = false;
            previous = character;
            continue;
        }
        if character == '\\' && quote == Some('"') {
            escaped = true;
            previous = character;
            continue;
        }
        if let Some(active) = quote {
            if character == active {
                quote = None;
            }
        } else if character == '"' || character == '\'' {
            quote = Some(character);
        } else if character == '#' && (index == 0 || previous.is_whitespace()) {
            return &value[..index];
        }
        previous = character;
    }
    value
}

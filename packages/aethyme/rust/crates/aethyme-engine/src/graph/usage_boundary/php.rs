//! Compacting and comparing text.

use super::*;

pub(super) fn php_type_declaration(line: &str) -> Option<(String, String)> {
    let tokens = identifier_tokens(line);
    for (index, token) in tokens.iter().enumerate() {
        if matches!(*token, "class" | "interface" | "trait") {
            let name = tokens.get(index + 1)?;
            if name.is_empty() {
                return None;
            }
            return Some(((*token).to_string(), (*name).to_string()));
        }
    }
    None
}

pub(super) fn php_function_name(line: &str) -> Option<String> {
    let function_start = line.find("function")?;
    let before = line[..function_start].chars().next_back();
    let after_keyword = function_start + "function".len();
    let after = line[after_keyword..].chars().next();
    if before.is_some_and(is_identifier_char) || after.is_some_and(is_identifier_char) {
        return None;
    }
    let mut chars = line[after_keyword..].trim_start().chars().peekable();
    if chars.peek().is_some_and(|value| *value == '&') {
        chars.next();
    }
    while chars.peek().is_some_and(|value| value.is_whitespace()) {
        chars.next();
    }
    let mut name = String::new();
    while chars.peek().is_some_and(|value| is_identifier_char(*value)) {
        name.push(chars.next().expect("peeked char"));
    }
    if name.is_empty() { None } else { Some(name) }
}

pub(super) fn is_public_php_method(line: &str) -> bool {
    let tokens = identifier_tokens(line);
    let Some(function_position) = tokens.iter().position(|token| *token == "function") else {
        return false;
    };
    let modifiers = &tokens[..function_position];
    modifiers.contains(&"public")
        && !modifiers.contains(&"private")
        && !modifiers.contains(&"protected")
}

pub(super) fn is_exported_top_level_function(line: &str) -> bool {
    let tokens = identifier_tokens(line);
    let Some(function_position) = tokens.iter().position(|token| *token == "function") else {
        return false;
    };
    let modifiers = &tokens[..function_position];
    !modifiers.contains(&"private")
        && !modifiers.contains(&"protected")
        && !modifiers.contains(&"public")
}

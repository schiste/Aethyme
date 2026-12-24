//! Compacting and comparing text.

use super::*;

pub(super) fn source_line_calls_symbol(line: &str, symbol: &ScopedSymbol) -> bool {
    if is_function_declaration_for(line, &symbol.fact.name) {
        return false;
    }
    if symbol.fact.parent_class.is_some() {
        return contains_method_call(line, &symbol.fact.name);
    }
    contains_top_level_call(line, &symbol.fact.name)
}

fn contains_method_call(line: &str, name: &str) -> bool {
    let compact = compact_code(line);
    compact.contains(&format!("->{name}("))
        || compact.contains(&format!("?->{name}("))
        || compact.contains(&format!("::{name}("))
}

fn contains_top_level_call(line: &str, name: &str) -> bool {
    let compact = compact_code(line);
    if compact.contains(&format!("->{name}("))
        || compact.contains(&format!("?->{name}("))
        || compact.contains(&format!("::{name}("))
    {
        return false;
    }
    let needle = format!("{name}(");
    let mut offset = 0;
    while let Some(position) = compact[offset..].find(&needle) {
        let absolute = offset + position;
        let previous = compact[..absolute].chars().next_back();
        if previous.is_none_or(|value| !is_identifier_char(value) && value != '$') {
            return true;
        }
        offset = absolute + needle.len();
    }
    false
}

fn is_function_declaration_for(line: &str, name: &str) -> bool {
    php_function_name(line).is_some_and(|declared| declared == name)
}

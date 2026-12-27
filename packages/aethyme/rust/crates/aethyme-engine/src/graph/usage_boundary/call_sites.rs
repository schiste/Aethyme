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

fn is_function_declaration_for(line: &str, name: &str) -> bool {
    php_function_name(line).is_some_and(|declared| declared == name)
}
